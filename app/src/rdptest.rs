//! Test doubles for the session: an RDP server, and the clipboard of this computer.
//!
//! The server shows a purple square in the top left corner, then takes every size the client
//! asks for and shows the square again at the new size. After every picture it shows its pointer
//! shape, and it remembers the keys the client sends. Its clipboard has the file transfer a
//! Windows server has: a test pastes what the client announced and reads the files.
//! [`TestPasteboard`] replaces the clipboard of this computer for the time of a test.

use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp::cliprdr::pdu::{
    ClipboardFileAttributes, ClipboardFormat, ClipboardFormatId, ClipboardFormatName,
    ClipboardGeneralCapabilityFlags, FileContentsFlags, FileContentsRequest, FileContentsResponse,
    FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId,
};
use ironrdp::core::impl_as_any;
use ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout;
use ironrdp_egfx::pdu::{CapabilitiesAdvertisePdu, CapabilitySet};
use ironrdp_egfx::server::{GraphicsPipelineHandler, GraphicsPipelineServer};
use ironrdp_server::{
    BitmapUpdate, CliprdrServerFactory, Credentials, DesktopSize, DisplayContext, DisplayUpdate,
    EgfxServerMessage, GfxContext, GfxDvcBridge, GfxServerFactory, GfxServerHandle, KeyboardEvent,
    PixelFormat, RGBAPointer, RdpServer, RdpServerDisplay, RdpServerDisplayUpdates,
    RdpServerInputHandler, ServerEvent, ServerEventSender, ServerResult, TlsIdentityCtx,
};

/// The size the server starts with.
pub(crate) const INITIAL_SIZE: DesktopSize = DesktopSize {
    width: 1920,
    height: 1080,
};

/// The side of the purple square the server shows in the top left corner.
const SQUARE: u16 = 64;

/// The square's pixels: blue, green, red, alpha, four bytes each.
fn square_pixels() -> Vec<u8> {
    let mut data = vec![0u8; usize::from(SQUARE) * usize::from(SQUARE) * 4];
    for pixel in data.as_chunks_mut::<4>().0 {
        *pixel = [0x40, 0x20, 0xC0, 0xFF];
    }
    data
}

/// The color of the square's pixels, as the client's framebuffer stores it: red, green, blue.
pub(crate) const SQUARE_RGB: (u8, u8, u8) = (0xC0, 0x20, 0x40);

/// The side of the pointer shape the server shows.
const POINTER: u16 = 32;
/// Where that pointer's hot spot is, from its top left corner.
pub(crate) const POINTER_HOTSPOT: (u16, u16) = (3, 2);

/// The server's pointer: an opaque shape, `POINTER` pixels to a side.
fn pointer_shape() -> DisplayUpdate {
    let mut data = vec![0u8; usize::from(POINTER) * usize::from(POINTER) * 4];
    for pixel in data.as_chunks_mut::<4>().0 {
        *pixel = [0x20, 0xC0, 0x40, 0xFF];
    }
    DisplayUpdate::RGBAPointer(RGBAPointer {
        cache_index: 0,
        width: POINTER,
        height: POINTER,
        hot_x: POINTER_HOTSPOT.0,
        hot_y: POINTER_HOTSPOT.1,
        data,
    })
}

/// Whether the session's last frame is `size` and shows this server's picture: the square
/// in the top left corner on a black desktop.
pub(crate) fn shows_the_square(session: &crate::session::Session, size: (u16, u16)) -> bool {
    session.frame_size() == Some(size)
        && session.frame_pixel(10, 10) == Some(SQUARE_RGB)
        && session.frame_pixel(500, 500) == Some((0, 0, 0))
}

/// The server's graphics pipeline, for the clients that advertise it. A Windows server sends
/// a client without H.264 uncompressed frames through it, so the test server does the same;
/// the display reaches it through `DisplayContext::gfx_handle`.
#[derive(Clone, Default)]
struct TestGfx(Arc<Mutex<TestGfxState>>);

#[derive(Default)]
struct TestGfxState {
    /// Set by the server: where its event loop is told that the pipeline has messages to send.
    events: Option<tokio::sync::mpsc::UnboundedSender<ServerEvent>>,
    pipeline: Option<GfxServerHandle>,
}

impl TestGfx {
    /// Shows the square on an output of `size` through the pipeline: a reset to that size,
    /// then a surface with the square, mapped to the top left corner of the output.
    /// `false` when the client asked for no pipeline.
    fn show(&self, size: DesktopSize) -> bool {
        let state = self.0.lock().expect("graphics state");
        let (Some(events), Some(pipeline)) = (&state.events, &state.pipeline) else {
            return false;
        };
        let mut pipeline = pipeline.lock().expect("pipeline");
        if !pipeline.is_ready() {
            return false;
        }
        let Some(channel_id) = pipeline.channel_id() else {
            return false;
        };
        pipeline.resize(size.width, size.height);
        let Some(surface) = pipeline.create_surface(SQUARE, SQUARE) else {
            return false;
        };
        if !pipeline.map_surface_to_output(surface, 0, 0) {
            return false;
        }
        pipeline.send_uncompressed_frame(surface, &square_pixels(), SQUARE, SQUARE, 0);
        let Ok(messages) = ironrdp_dvc::encode_dvc_messages(
            channel_id,
            pipeline.drain_output(),
            ironrdp_svc::ChannelFlags::empty(),
        ) else {
            return false;
        };
        events
            .send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
                messages,
            }))
            .is_ok()
    }

    /// Whether the client and the server agreed on a graphics pipeline codec.
    fn negotiated(&self) -> bool {
        self.0
            .lock()
            .expect("graphics state")
            .pipeline
            .as_ref()
            .is_some_and(|pipeline| pipeline.lock().expect("pipeline").is_ready())
    }
}

struct TestGfxFactory(TestGfx);

impl ServerEventSender for TestGfxFactory {
    fn set_sender(&mut self, sender: tokio::sync::mpsc::UnboundedSender<ServerEvent>) {
        self.0.0.lock().expect("graphics state").events = Some(sender);
    }
}

impl GfxServerFactory for TestGfxFactory {
    fn build_gfx_handler(&self, _context: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        struct Handler;
        impl GraphicsPipelineHandler for Handler {
            fn capabilities_advertise(&mut self, _pdu: &CapabilitiesAdvertisePdu) {}
            fn on_ready(&mut self, _negotiated: &CapabilitySet) {}
        }
        Box::new(Handler)
    }

    /// Also keeps the pipeline for the display, instead of the bridge alone.
    fn build_server_with_handle(
        &self,
        context: GfxContext,
    ) -> Option<(GfxDvcBridge, GfxServerHandle)> {
        let pipeline = Arc::new(Mutex::new(GraphicsPipelineServer::new(
            self.build_gfx_handler(context),
        )));
        self.0.0.lock().expect("graphics state").pipeline = Some(pipeline.clone());
        Some((GfxDvcBridge::new(pipeline.clone()), pipeline))
    }
}

/// The clipboard of this computer for the time of a test. It holds the files a test puts on it
/// and nothing else — no text, no image — and it stands in for the real one, which a test
/// therefore neither reads nor clears.
///
/// The replacement is process-wide: a test holds [`CLIPBOARD_LOCK`] for as long as this lives.
#[cfg(target_os = "macos")]
pub(crate) struct TestPasteboard;

/// Serializes the tests that replace the clipboard.
#[cfg(target_os = "macos")]
pub(crate) static CLIPBOARD_LOCK: Mutex<()> = Mutex::new(());

#[cfg(target_os = "macos")]
impl TestPasteboard {
    /// Puts `files` on the clipboard; an empty list is an empty clipboard.
    pub(crate) fn install(files: &[std::path::PathBuf]) -> Self {
        ironrdp_cliprdr_native::macos_test_support::set_test_pasteboard(Some(files.to_vec()));
        Self
    }

    /// Puts other files on the clipboard, which the session notices as a copy the user made.
    pub(crate) fn replace(&mut self, files: &[std::path::PathBuf]) {
        ironrdp_cliprdr_native::macos_test_support::set_test_pasteboard(Some(files.to_vec()));
    }
}

#[cfg(target_os = "macos")]
impl Drop for TestPasteboard {
    fn drop(&mut self) {
        ironrdp_cliprdr_native::macos_test_support::set_test_pasteboard(None);
    }
}

/// The clipboard of the server, with the file transfer a Windows server has. It offers nothing
/// of its own: a test pastes what the client announced and reads the files, as Explorer does.
#[derive(Clone, Default)]
struct TestClipboard(Arc<Mutex<TestClipboardState>>);

#[derive(Default)]
struct TestClipboardState {
    /// Set by the server: where its event loop is told that the clipboard has messages to send.
    events: Option<tokio::sync::mpsc::UnboundedSender<ServerEvent>>,
    /// How many format lists the client sent. The first one means the channel initialized.
    format_lists: usize,
    /// The ID of every file list the client announced, oldest first.
    file_lists: Vec<ClipboardFormatId>,
    /// The file lists the server received when a test pasted them, oldest first.
    pasted_lists: Vec<Vec<RemoteFile>>,
    /// The requests the server sent, by stream ID: `true` asks for the size of a file.
    requests: HashMap<u32, bool>,
    /// What the server read for each answered request.
    contents: HashMap<u32, FileRead>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    next_stream_id: u32,
}

/// A file of a list the client offered, as the server sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteFile {
    /// The file's place in the list: `payload`, `payload\nested`, `payload\nested\file`.
    pub(crate) path: String,
    pub(crate) is_directory: bool,
    /// Zero for a directory.
    pub(crate) size: u64,
}

impl From<&FileDescriptor> for RemoteFile {
    fn from(descriptor: &FileDescriptor) -> Self {
        let path = match &descriptor.relative_path {
            Some(parent) if !parent.is_empty() => format!("{parent}\\{}", descriptor.name),
            _ => descriptor.name.clone(),
        };
        Self {
            path,
            is_directory: descriptor
                .attributes
                .is_some_and(|attributes| attributes.contains(ClipboardFileAttributes::DIRECTORY)),
            size: descriptor.file_size.unwrap_or(0),
        }
    }
}

/// What the server read from the client's clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FileRead {
    /// A file's size, which the server asks for first.
    Size(u64),
    /// Bytes of a file.
    Bytes(Vec<u8>),
    /// The client refused the request.
    Refused,
}

struct TestClipboardFactory(TestClipboard);

impl CliprdrServerFactory for TestClipboardFactory {}

impl ServerEventSender for TestClipboardFactory {
    fn set_sender(&mut self, sender: tokio::sync::mpsc::UnboundedSender<ServerEvent>) {
        self.0.0.lock().expect("clipboard state").events = Some(sender);
    }
}

impl CliprdrBackendFactory for TestClipboardFactory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(TestClipboardBackend(self.0.clone()))
    }
}

struct TestClipboardBackend(TestClipboard);

impl std::fmt::Debug for TestClipboardBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TestClipboardBackend")
    }
}

impl_as_any!(TestClipboardBackend);

impl CliprdrBackend for TestClipboardBackend {
    fn temporary_directory(&self) -> &str {
        "."
    }

    /// What a Windows server negotiates.
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::STREAM_FILECLIP_ENABLED
            | ClipboardGeneralCapabilityFlags::FILECLIP_NO_FILE_PATHS
            | ClipboardGeneralCapabilityFlags::CAN_LOCK_CLIPDATA
            | ClipboardGeneralCapabilityFlags::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let mut state = self.0.state();
        state.format_lists += 1;
        state.file_lists.extend(
            formats
                .iter()
                .filter(|format| {
                    format
                        .name()
                        .is_some_and(|name| name.value() == ClipboardFormatName::FILE_LIST.value())
                })
                .map(ClipboardFormat::id),
        );
    }

    fn on_format_data_request(&mut self, _: FormatDataRequest) {}
    fn on_format_data_response(&mut self, _: FormatDataResponse<'_>) {}

    /// The answer to a paste of a file list: the channel parsed it and hands it over.
    fn on_remote_file_list(&mut self, files: &[FileDescriptor], _clip_data_id: Option<u32>) {
        self.0
            .state()
            .pasted_lists
            .push(files.iter().map(RemoteFile::from).collect());
    }

    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        let mut state = self.0.state();
        let Some(asks_size) = state.requests.remove(&response.stream_id()) else {
            return;
        };
        let data = response.data();
        let read = if response.is_error() {
            FileRead::Refused
        } else if asks_size && data.len() == 8 {
            FileRead::Size(u64::from_le_bytes(data.try_into().expect("eight bytes")))
        } else {
            FileRead::Bytes(data.to_vec())
        };
        state.contents.insert(response.stream_id(), read);
    }

    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

impl TestClipboard {
    fn state(&self) -> std::sync::MutexGuard<'_, TestClipboardState> {
        self.0.lock().expect("clipboard state")
    }

    /// Pastes the file list the client announced last: the server asks for it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn paste_file_list(&self) -> bool {
        let state = self.state();
        let (Some(events), Some(format)) = (state.events.clone(), state.file_lists.last().copied())
        else {
            return false;
        };
        events
            .send(ServerEvent::Clipboard(ClipboardMessage::SendInitiatePaste(
                format,
            )))
            .is_ok()
    }

    /// Sends a request for file `index` of the pasted list and returns the stream ID to read its
    /// answer under.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    fn request_file(
        &self,
        index: usize,
        flags: FileContentsFlags,
        position: u64,
        requested_size: u32,
    ) -> Option<u32> {
        let index = i32::try_from(index).ok()?;
        let mut state = self.state();
        let events = state.events.clone()?;
        let stream_id = state.next_stream_id;
        state.next_stream_id += 1;
        state
            .requests
            .insert(stream_id, flags.contains(FileContentsFlags::SIZE));
        events
            .send(ServerEvent::Clipboard(
                ClipboardMessage::SendFileContentsRequest(FileContentsRequest {
                    stream_id,
                    index,
                    flags,
                    position,
                    requested_size,
                    data_id: None,
                }),
            ))
            .ok()?;
        Some(stream_id)
    }
}

/// How the server applies a size the client asks for. A Windows server that remotes graphics
/// through the pipeline restarts the pipeline alone (MS-RDPEDISP, section 1.3); a server
/// without the pipeline deactivates and reactivates the session instead.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ResizeStyle {
    #[default]
    Reactivation,
    PipelineReset,
}

/// What the server shows: the sizes the client asked for through Display Control,
/// each answered with a resize of the same session.
#[derive(Default)]
struct TestDisplay {
    requested: Mutex<Vec<DesktopSize>>,
    /// How many of the requested sizes were sent as a resize.
    handled: AtomicUsize,
    gfx: TestGfx,
    style: ResizeStyle,
    /// The keys the client sent: whether each was pressed, and its scan code.
    keys: Mutex<Vec<(bool, u8)>>,
}

impl TestDisplay {
    /// The next requested size that was not sent yet, if any.
    fn pending_resize(&self) -> Option<DesktopSize> {
        let requested = self.requested.lock().expect("requested sizes");
        let handled = self.handled.load(Ordering::SeqCst);
        requested.get(handled).copied()
    }

    fn resize_sent(&self) {
        self.handled.fetch_add(1, Ordering::SeqCst);
    }

    /// The sizes the client asked for, in order.
    fn requested(&self) -> Vec<(u16, u16)> {
        self.requested
            .lock()
            .expect("requested sizes")
            .iter()
            .map(|size| (size.width, size.height))
            .collect()
    }
}

#[derive(Clone)]
struct TestHandler(Arc<TestDisplay>);

impl RdpServerInputHandler for TestHandler {
    fn keyboard(&mut self, event: KeyboardEvent) {
        let key = match event {
            KeyboardEvent::Pressed { code, .. } => Some((true, code)),
            KeyboardEvent::Released { code, .. } => Some((false, code)),
            _ => None,
        };
        if let Some(key) = key {
            self.0.keys.lock().expect("keys").push(key);
        }
    }

    fn mouse(&mut self, _event: ironrdp_server::MouseEvent) {}
}

struct TestUpdates {
    sent: bool,
    /// Whether the pointer was shown after the picture that was sent last.
    pointer_sent: bool,
    /// The size the session has now: what `size()` answered when this activation started.
    size: DesktopSize,
    /// Whether the client advertised a graphics pipeline for this connection.
    has_pipeline: bool,
    display: Arc<TestDisplay>,
}

impl TestUpdates {
    /// The server's pointer, a moment after the picture it sent, as when the pointer moves
    /// onto something else. The future stays alive meanwhile: the server is waiting in it.
    async fn show_pointer(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.pointer_sent = true;
        Ok(Some(pointer_shape()))
    }
}

#[async_trait]
impl RdpServerDisplayUpdates for TestUpdates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        // Checked before every await: the server may drop this future between polls.
        if let Some(size) = self.display.pending_resize() {
            if self.has_pipeline && self.display.style == ResizeStyle::PipelineReset {
                // Counted as sent only once the picture has left, like the first one below.
                if self.display.gfx.show(size) {
                    self.display.resize_sent();
                    self.size = size;
                    self.sent = true;
                    self.pointer_sent = false;
                } else {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } else {
                self.display.resize_sent();
                return Ok(Some(DisplayUpdate::Resize(size)));
            }
        }
        if self.sent {
            if !self.pointer_sent {
                return self.show_pointer().await;
            }
            tokio::time::sleep(Duration::from_secs(3600)).await;
            return Ok(None);
        }

        // The pipeline opens shortly after the session starts, and this future may be dropped
        // while it waits: the square is marked as sent only once it has left.
        let size = self.size;
        if self.has_pipeline {
            for _ in 0..300 {
                if self.display.gfx.show(size) {
                    self.sent = true;
                    return self.show_pointer().await;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }

        // Without a pipeline the square travels as a bitmap update.
        self.sent = true;
        let width = std::num::NonZeroU16::new(SQUARE).expect("width");
        let height = std::num::NonZeroU16::new(SQUARE).expect("height");
        let stride = std::num::NonZeroUsize::new(usize::from(SQUARE) * 4).expect("stride");
        Ok(Some(DisplayUpdate::Bitmap(BitmapUpdate {
            x: 0,
            y: 0,
            width,
            height,
            format: PixelFormat::BgrA32,
            data: square_pixels().into(),
            stride,
        })))
    }
}

#[async_trait]
impl RdpServerDisplay for TestHandler {
    /// The last size the client asked for; `INITIAL_SIZE` until it asks.
    async fn size(&mut self) -> DesktopSize {
        let requested = self.0.requested.lock().expect("requested sizes");
        let applied = self.0.handled.load(Ordering::SeqCst);
        applied
            .checked_sub(1)
            .and_then(|index| requested.get(index).copied())
            .unwrap_or(INITIAL_SIZE)
    }

    async fn updates(
        &mut self,
        context: DisplayContext,
    ) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        let size = self.size().await;
        Ok(Box::new(TestUpdates {
            sent: false,
            pointer_sent: false,
            size,
            has_pipeline: context.gfx_handle.is_some(),
            display: self.0.clone(),
        }))
    }

    fn request_layout(&mut self, layout: DisplayControlMonitorLayout) {
        let (width, height) = layout.desktop_size();
        self.0
            .requested
            .lock()
            .expect("requested sizes")
            .push(DesktopSize {
                width: u16::try_from(width).expect("layout width"),
                height: u16::try_from(height).expect("layout height"),
            });
    }
}

pub(crate) struct TestServer {
    port: u16,
    display: Arc<TestDisplay>,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    clipboard: TestClipboard,
    /// Keeps the certificate files on disk for as long as the server runs.
    pub(crate) certificates: tempfile::TempDir,
}

impl TestServer {
    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// Whether the client and the server agreed on a graphics pipeline codec.
    pub(crate) fn graphics_negotiated(&self) -> bool {
        self.display.gfx.negotiated()
    }

    /// The sizes the client asked for through Display Control, in order.
    pub(crate) fn requested_sizes(&self) -> Vec<(u16, u16)> {
        self.display.requested()
    }

    /// The keys the client sent, in order: whether each was pressed, and its scan code.
    pub(crate) fn keys(&self) -> Vec<(bool, u8)> {
        self.display.keys.lock().expect("keys").clone()
    }

    /// How many format lists the client sent on the clipboard channel. Zero while the channel
    /// is not initialized, one after the answer that initializes it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn format_lists(&self) -> usize {
        self.clipboard.state().format_lists
    }

    /// How many of them announce files.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn file_lists(&self) -> usize {
        self.clipboard.state().file_lists.len()
    }

    /// The file lists the server received when a test pasted them, oldest first.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn pasted_lists(&self) -> Vec<Vec<RemoteFile>> {
        self.clipboard.state().pasted_lists.clone()
    }

    /// What the server read for a request, once the client answered it.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn file_contents(&self, stream_id: u32) -> Option<FileRead> {
        self.clipboard.state().contents.get(&stream_id).cloned()
    }

    /// Pastes the file list the client announced last, as Explorer does on a paste.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn paste_file_list(&self) -> bool {
        self.clipboard.paste_file_list()
    }

    /// Asks for the size of file `index` of the pasted list; returns where to read the answer.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn file_size(&self, index: usize) -> Option<u32> {
        self.clipboard
            .request_file(index, FileContentsFlags::SIZE, 0, 8)
    }

    /// Asks for up to `length` bytes of file `index` from `position`; returns where to read the
    /// answer.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn file_bytes(&self, index: usize, position: u64, length: u32) -> Option<u32> {
        self.clipboard
            .request_file(index, FileContentsFlags::RANGE, position, length)
    }
}

/// Starts the server on a free local port and waits until it takes connections.
/// It lets `user` / `pass` in.
pub(crate) fn start_test_server() -> TestServer {
    start_server_with(ResizeStyle::Reactivation)
}

/// The same server applying every size like Windows does with the graphics pipeline.
pub(crate) fn start_pipeline_reset_server() -> TestServer {
    start_server_with(ResizeStyle::PipelineReset)
}

fn start_server_with(style: ResizeStyle) -> TestServer {
    let dir = tempfile::tempdir().expect("tempdir");
    let cert_path = dir.path().join("cert.pem");
    let key_path = dir.path().join("key.pem");
    let certified = rcgen::generate_simple_self_signed(vec!["localhost".to_owned()]).expect("cert");
    std::fs::write(&cert_path, certified.cert.pem()).expect("cert file");
    std::fs::write(&key_path, certified.signing_key.serialize_pem()).expect("key file");

    let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);

    let display = Arc::new(TestDisplay {
        style,
        ..TestDisplay::default()
    });
    let handler = TestHandler(display.clone());
    let gfx = TestGfxFactory(display.gfx.clone());
    let clipboard = TestClipboard::default();
    let cliprdr = TestClipboardFactory(clipboard.clone());
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("server runtime");
        runtime.block_on(async move {
            let identity =
                TlsIdentityCtx::init_from_paths(&cert_path, &key_path).expect("TLS identity");
            let acceptor = identity.make_acceptor().expect("TLS acceptor");
            // RemoteFX is the one bitmap codec of this server the client decodes.
            let codecs = ironrdp::pdu::rdp::capability_sets::server_codecs_capabilities(&[
                "qoi:off", "qoiz:off",
            ])
            .expect("codecs");
            let mut server = RdpServer::builder()
                .with_addr(SocketAddr::from(([127, 0, 0, 1], port)))
                .with_hybrid(acceptor, identity.pub_key)
                .with_input_handler(handler.clone())
                .with_display_handler(handler)
                .with_bitmap_codecs(codecs)
                .with_gfx_factory(Some(Box::new(gfx)))
                .with_cliprdr_factory(Some(Box::new(cliprdr)))
                .build();
            server.set_credentials(Some(Credentials {
                username: "user".to_owned(),
                password: "pass".to_owned(),
                domain: None,
            }));
            let _ = server.run().await;
        });
    });

    for _ in 0..100 {
        if TcpStream::connect(("127.0.0.1", port)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    TestServer {
        port,
        display,
        clipboard,
        certificates: dir,
    }
}
