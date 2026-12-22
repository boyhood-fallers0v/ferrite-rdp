use std::fs;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, TextureOptions, pos2, vec2};
use image::{ImageFormat, RgbImage};
use ironrdp::client::config::{ClipboardType, ConfigBuilder, Destination};
use ironrdp::client::output_channel::output_channel;
use ironrdp::client::rdp::{
    DesktopUpdate, RdpClient, RdpInputEvent, RdpInputSender, RdpOutputEvent,
};
#[cfg(any(target_os = "macos", windows))]
use ironrdp::cliprdr::backend::{ClipboardMessage, ClipboardMessageProxy};
use ironrdp::input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp::pdu::rdp::capability_sets::MajorPlatformType;
#[cfg(any(target_os = "macos", windows))]
use ironrdp_cliprdr_native::StubClipboard;
use ironrdp_tls::CertificateValidation;
use smallvec::SmallVec;

use crate::keymap;
use crate::store::{Connection, DisplayMode, Settings};

/// How long a closing session is waited for before the close is forced.
const FORCE_CLOSE_AFTER: Duration = Duration::from_secs(3);
/// How often the clipboard is looked at while a copy is moving through it.
#[cfg(target_os = "macos")]
const CLIPBOARD_BUSY_POLL: Duration = Duration::from_millis(30);

#[cfg(target_os = "macos")]
type NativeClipboard = ironrdp_cliprdr_native::MacClipboard;
#[cfg(windows)]
type NativeClipboard = ironrdp_cliprdr_native::WinClipboard;
#[cfg(not(any(target_os = "macos", windows)))]
type NativeClipboard = ();

enum SessionEvent {
    Rdp(RdpOutputEvent),
    ThreadFailed(String),
    Finished,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RemoteModifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    logo: bool,
}

#[derive(Clone)]
struct RawFrame {
    buffer: Vec<u32>,
    width: u16,
    height: u16,
}

impl RawFrame {
    /// Copies a changed region into the frame; the rest of the picture stays as it was.
    fn apply_region(
        &mut self,
        pixels: &[u32],
        left: usize,
        top: usize,
        region_width: usize,
        region_height: usize,
    ) {
        for row in 0..region_height {
            let destination = (top + row) * usize::from(self.width) + left;
            let source = row * region_width;
            self.buffer[destination..destination + region_width]
                .copy_from_slice(&pixels[source..source + region_width]);
        }
    }
}

/// The pointer shape the session sent last, ready to be drawn.
struct PointerShape {
    texture: egui::TextureHandle,
    width: u16,
    height: u16,
    /// The point of the shape that sits under the pointer, from its top left corner.
    hotspot: (u16, u16),
}

impl PointerShape {
    /// `None` for a shape whose pixels do not match its size.
    fn new(
        ctx: &egui::Context,
        size: (u16, u16),
        hotspot: (u16, u16),
        rgba: &[u8],
    ) -> Option<Self> {
        let pixels = usize::from(size.0) * usize::from(size.1);
        if size.0 == 0 || size.1 == 0 || rgba.len() != pixels * 4 {
            return None;
        }
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [usize::from(size.0), usize::from(size.1)],
            rgba,
        );
        Some(Self {
            texture: ctx.load_texture("ferrite-rdp-pointer", image, TextureOptions::NEAREST),
            width: size.0,
            height: size.1,
            hotspot,
        })
    }
}

pub struct Session {
    pub name: String,
    pub host_label: String,
    pub status: String,
    pub clipboard_note: String,
    /// Whether the keys of this computer go to the session.
    keyboard_capture: bool,
    pub connected: bool,
    pub login_complete: bool,
    pub resize_fallback: bool,
    cursor_visible: bool,
    /// The shape the session sent last; `None` until it sends one, and after it asks
    /// for the default pointer.
    pointer: Option<PointerShape>,
    pub ended: Option<String>,
    /// The session ended the way it should: the server closed it, or the user did.
    pub ended_gracefully: bool,
    pub remote_size: (u16, u16),
    clipboard_active: bool,
    last_frame: Option<RawFrame>,
    map_cmd_to_ctrl: bool,
    input: RdpInputSender,
    input_database: Database,
    events: Receiver<SessionEvent>,
    thread: Option<JoinHandle<()>>,
    texture: Option<egui::TextureHandle>,
    image_rect: Option<Rect>,
    remote_modifiers: RemoteModifiers,
    mouse_down: bool,
    close_requested_at: Option<Instant>,
    force_close_sent: bool,
    thread_finished: bool,
    #[allow(dead_code)]
    clipboard: Option<NativeClipboard>,
}

impl Session {
    pub fn start(
        entry: &Connection,
        password: &str,
        settings: &Settings,
        ctx: &egui::Context,
    ) -> Result<Self> {
        let clipboard_enabled = settings.clipboard_enabled;
        let scale_factor = (ctx.pixels_per_point() * 100.0).round().clamp(100.0, 500.0) as u32;
        let config = build_config(entry, password, settings, scale_factor)?;
        let (output_sender, output_receiver) = output_channel(64);
        // Changed regions only: a blinking caret must not copy and upload the whole desktop.
        let client = RdpClient::new(config, output_sender).with_desktop_updates();
        let input = client.input_sender();

        let (client, clipboard, clipboard_note) = if clipboard_enabled {
            attach_native_clipboard(client, &input, ctx)
        } else {
            (client, None, "disabled".to_owned())
        };

        let (event_sender, event_receiver) = mpsc::channel();
        let repaint_ctx = ctx.clone();
        let close_handle = input.clone();
        let thread = std::thread::Builder::new()
            .name("ferrite-rdp-session".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(error) => {
                        let _ = event_sender.send(SessionEvent::ThreadFailed(format!(
                            "could not create the runtime: {error}"
                        )));
                        let _ = event_sender.send(SessionEvent::Finished);
                        repaint_ctx.request_repaint();
                        return;
                    }
                };

                let forward_sender = event_sender.clone();
                let forward_ctx = repaint_ctx.clone();
                runtime.block_on(async move {
                    let forward = tokio::spawn(async move {
                        let mut output_receiver = output_receiver;
                        while let Some(event) = output_receiver.recv().await {
                            let terminal = matches!(
                                event,
                                RdpOutputEvent::ConnectionFailure(_)
                                    | RdpOutputEvent::Terminated(_)
                            );
                            if forward_sender.send(SessionEvent::Rdp(event)).is_err() {
                                close_handle.request_close();
                                break;
                            }
                            forward_ctx.request_repaint();
                            if terminal {
                                break;
                            }
                        }
                    });

                    client.run().await;
                    let _ = forward.await;
                });

                let _ = event_sender.send(SessionEvent::Finished);
                repaint_ctx.request_repaint();
            })
            .context("could not start the RDP session thread")?;

        Ok(Self {
            name: entry.display_name().to_owned(),
            host_label: entry.endpoint(),
            status: format!("Connecting to {}…", entry.endpoint()),
            clipboard_note,
            keyboard_capture: true,
            connected: false,
            login_complete: false,
            resize_fallback: false,
            cursor_visible: true,
            pointer: None,
            ended: None,
            ended_gracefully: false,
            remote_size: (entry.desktop_width, entry.desktop_height),
            clipboard_active: true,
            last_frame: None,
            map_cmd_to_ctrl: settings.map_cmd_to_ctrl,
            input,
            input_database: Database::new(),
            events: event_receiver,
            thread: Some(thread),
            texture: None,
            image_rect: None,
            remote_modifiers: RemoteModifiers::default(),
            mouse_down: false,
            close_requested_at: None,
            force_close_sent: false,
            thread_finished: false,
            clipboard,
        })
    }

    pub fn is_active(&self) -> bool {
        self.ended.is_none()
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        loop {
            match self.events.try_recv() {
                Ok(SessionEvent::Rdp(event)) => self.handle_output_event(event, ctx),
                Ok(SessionEvent::ThreadFailed(message)) => {
                    self.ended = Some(message);
                }
                Ok(SessionEvent::Finished) => {
                    self.thread_finished = true;
                    if self.ended.is_none() {
                        self.ended = Some("connection closed".to_owned());
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.thread_finished = true;
                    if self.ended.is_none() {
                        self.ended = Some("the session thread ended".to_owned());
                    }
                    break;
                }
            }
        }

        self.join_finished_thread();

        if let Some(started) = self.close_requested_at
            && self.ended.is_none()
            && started.elapsed() > FORCE_CLOSE_AFTER
            && !self.force_close_sent
        {
            self.force_close_sent = true;
            self.status = "Force closing…".to_owned();
            self.input.request_close();
        }

        // The clipboard is polled even while another window has the focus: a
        // copy started in the session must keep moving when the user switches
        // away to paste, for example into Finder. Focus only decides whether a
        // new local copy is announced, which the clipboard bridge enforces.
        #[cfg(target_os = "macos")]
        if self.ended.is_none()
            && let Some(clipboard) = &mut self.clipboard
        {
            clipboard.poll();
        }

        if self.ended.is_some() {
            self.release_remote_input();
        }
    }

    /// How long the window may sleep before this session needs another look: a close that
    /// is about to be forced, or a clipboard copy that is moving through. `None` means an
    /// event (the session thread, input, a clipboard waker, a focus change) wakes it.
    pub fn next_wakeup(&self) -> Option<Duration> {
        if self.ended.is_some() {
            return None;
        }
        let mut next: Option<Duration> = None;
        let mut consider = |wait: Duration| {
            next = Some(next.map_or(wait, |current: Duration| current.min(wait)));
        };
        if let Some(started) = self.close_requested_at
            && !self.force_close_sent
        {
            consider(FORCE_CLOSE_AFTER.saturating_sub(started.elapsed()));
        }
        #[cfg(target_os = "macos")]
        if let Some(clipboard) = &self.clipboard
            && clipboard.needs_poll()
        {
            consider(CLIPBOARD_BUSY_POLL);
        }
        next
    }

    fn join_finished_thread(&mut self) {
        if self.thread_finished
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }

    pub fn disconnect(&mut self) {
        if self.ended.is_some() {
            return;
        }
        self.status = "Disconnecting…".to_owned();
        self.close_requested_at = Some(Instant::now());
        self.input.request_graceful_close();
    }

    pub fn send_ctrl_alt_del(&mut self) {
        const CONTROL: Scancode = Scancode::from_u8(false, 0x1D);
        const ALT: Scancode = Scancode::from_u8(false, 0x38);
        const DELETE: Scancode = Scancode::from_u8(true, 0x53);
        self.send_operations(vec![
            Operation::KeyPressed(CONTROL),
            Operation::KeyPressed(ALT),
            Operation::KeyPressed(DELETE),
            Operation::KeyReleased(DELETE),
            Operation::KeyReleased(ALT),
            Operation::KeyReleased(CONTROL),
        ]);
    }

    pub fn set_clipboard_active(&mut self, active: bool) {
        if self.clipboard_active == active {
            return;
        }
        self.clipboard_active = active;
        #[cfg(any(target_os = "macos", windows))]
        if let Some(clipboard) = &mut self.clipboard {
            clipboard.set_announce_while_active(active);
        }
    }

    pub fn request_resize(&mut self, width: u16, height: u16, scale_factor: u32) {
        let width = width.clamp(640, 7680);
        let height = height.clamp(480, 4320);
        if self.remote_size == (width, height) && !self.resize_fallback {
            return;
        }
        if let Err(error) = self.input.try_send(RdpInputEvent::Resize {
            width,
            height,
            scale_factor: scale_factor.clamp(100, 500),
            physical_size: None,
        }) {
            tracing::debug!(%error, "Dropping resize request because the session queue is full");
        }
    }

    #[cfg(test)]
    pub(crate) fn frame_size(&self) -> Option<(u16, u16)> {
        self.last_frame
            .as_ref()
            .map(|frame| (frame.width, frame.height))
    }

    /// The red, green and blue of the pixel at `x`, `y` in the last frame.
    #[cfg(test)]
    pub(crate) fn frame_pixel(&self, x: u16, y: u16) -> Option<(u8, u8, u8)> {
        let frame = self.last_frame.as_ref()?;
        let pixel = *frame
            .buffer
            .get(usize::from(y) * usize::from(frame.width) + usize::from(x))?;
        Some((
            ((pixel >> 16) & 0xff) as u8,
            ((pixel >> 8) & 0xff) as u8,
            (pixel & 0xff) as u8,
        ))
    }

    pub fn save_preview(&self, path: &Path) -> Result<bool> {
        let Some(frame) = &self.last_frame else {
            return Ok(false);
        };
        if frame.width == 0 || frame.height == 0 {
            return Ok(false);
        }
        let scale = (640.0 / f32::from(frame.width))
            .min(360.0 / f32::from(frame.height))
            .min(1.0);
        let width = ((f32::from(frame.width) * scale).round() as u32).max(1);
        let height = ((f32::from(frame.height) * scale).round() as u32).max(1);
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            let source_y = ((y as f32) / scale) as u16;
            let row = usize::from(source_y.min(frame.height.saturating_sub(1)))
                * usize::from(frame.width);
            for x in 0..width {
                let source_x = ((x as f32) / scale) as u16;
                let pixel =
                    frame.buffer[row + usize::from(source_x.min(frame.width.saturating_sub(1)))];
                rgb.push(((pixel >> 16) & 0xff) as u8);
                rgb.push(((pixel >> 8) & 0xff) as u8);
                rgb.push((pixel & 0xff) as u8);
            }
        }
        let image = RgbImage::from_raw(width, height, rgb)
            .ok_or_else(|| anyhow::anyhow!("could not build the preview"))?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("could not create directory {}", parent.display()))?;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("preview.png");
        let tmp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
        image
            .save_with_format(&tmp, ImageFormat::Png)
            .with_context(|| format!("could not save {}", tmp.display()))?;
        #[cfg(windows)]
        if path.exists() {
            let _ = fs::remove_file(path);
        }
        fs::rename(&tmp, path).with_context(|| format!("could not replace {}", path.display()))?;
        Ok(true)
    }

    pub fn set_keyboard_capture(&mut self, capture: bool) {
        if self.keyboard_capture == capture {
            return;
        }
        self.keyboard_capture = capture;
        if !capture {
            self.release_remote_input();
        }
    }

    pub fn show_canvas(&mut self, ui: &mut egui::Ui) {
        let available = ui.available_size();
        if available.x <= 1.0 || available.y <= 1.0 {
            return;
        }

        let (canvas_rect, response) = ui.allocate_exact_size(available, Sense::click_and_drag());
        let painter = ui.painter();
        painter.rect_filled(canvas_rect, 0.0, Color32::from_rgb(16, 17, 20));

        let mut image_rect = None;
        if let Some(texture) = &self.texture {
            let (width, height) = self.remote_size;
            if width > 0 && height > 0 {
                let remote = vec2(f32::from(width), f32::from(height));
                let scale = (canvas_rect.width() / remote.x)
                    .min(canvas_rect.height() / remote.y)
                    .max(0.0);
                let display = remote * scale;
                let rect = Rect::from_center_size(canvas_rect.center(), display);
                painter.image(
                    texture.id(),
                    rect,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                image_rect = Some(rect);
            }
        } else {
            painter.text(
                canvas_rect.center(),
                Align2::CENTER_CENTER,
                "Waiting for the picture…",
                FontId::proportional(18.0),
                Color32::from_gray(160),
            );
        }
        let hovered = response.hovered();
        if hovered && self.ended.is_none() {
            // The session's pointer is drawn below, over the picture: the system's own
            // cursor stays out of its way.
            let drawn = self.pointer_is_drawn();
            ui.ctx().set_cursor_icon(if drawn || !self.cursor_visible {
                egui::CursorIcon::None
            } else {
                egui::CursorIcon::Default
            });
        }
        // The pointer where the system's is, in the size the picture gives its pixels.
        let position = ui
            .ctx()
            .input(|input| input.pointer.latest_pos())
            .filter(|pos| canvas_rect.contains(*pos));
        if self.cursor_visible
            && self.ended.is_none()
            && let (Some(rect), Some(position)) = (image_rect, position)
            && let Some(pointer_rect) = self.pointer_rect(position, rect)
        {
            painter.with_clip_rect(canvas_rect).image(
                self.pointer.as_ref().expect("pointer").texture.id(),
                pointer_rect,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        self.image_rect = image_rect;

        if let Some(rect) = image_rect {
            self.process_input(ui.ctx(), rect, hovered);
        }
    }

    /// Where the session's pointer is drawn when the pointer is at `position`: its hot spot
    /// there, and its pixels as large as the picture makes the session's.
    pub(crate) fn pointer_rect(&self, position: Pos2, image_rect: Rect) -> Option<Rect> {
        let pointer = self.pointer.as_ref()?;
        let (remote_width, remote_height) = self.remote_size;
        if remote_width == 0 || remote_height == 0 {
            return None;
        }
        let scale = vec2(
            image_rect.width() / f32::from(remote_width),
            image_rect.height() / f32::from(remote_height),
        );
        let hotspot = vec2(f32::from(pointer.hotspot.0), f32::from(pointer.hotspot.1));
        let size = vec2(f32::from(pointer.width), f32::from(pointer.height));
        Some(Rect::from_min_size(
            position - hotspot * scale,
            size * scale,
        ))
    }

    /// Whether the session's pointer is drawn: it sent a shape and did not hide its pointer.
    pub(crate) fn pointer_is_drawn(&self) -> bool {
        self.pointer.is_some() && self.cursor_visible
    }

    /// The size of the pointer shape the session sent last, and its hot spot.
    #[cfg(test)]
    pub(crate) fn pointer_shape(&self) -> Option<((u16, u16), (u16, u16))> {
        self.pointer
            .as_ref()
            .map(|pointer| ((pointer.width, pointer.height), pointer.hotspot))
    }

    fn handle_output_event(&mut self, event: RdpOutputEvent, ctx: &egui::Context) {
        match event {
            RdpOutputEvent::Authentication { certificate, .. } => {
                if certificate {
                    self.status = "TLS established".to_owned();
                }
            }
            RdpOutputEvent::Connected => {
                self.connected = true;
                self.status = "Connected".to_owned();
            }
            RdpOutputEvent::LoginComplete => {
                self.login_complete = true;
                self.status = "Signed in".to_owned();
            }
            RdpOutputEvent::Image {
                buffer,
                width,
                height,
            } => {
                self.ingest_image(ctx, buffer, width.get(), height.get());
            }
            RdpOutputEvent::DesktopUpdate(update) => {
                self.ingest_desktop_update(ctx, update);
            }
            RdpOutputEvent::ConnectionFailure(error) => {
                self.connected = false;
                self.ended = Some(format!("{}", error.report().with_locations()));
            }
            RdpOutputEvent::Terminated(result) => {
                self.connected = false;
                // Closed the proper way, by the server or by the user: not a failure to report.
                self.ended_gracefully = result.is_ok();
                self.ended = Some(match result {
                    Ok(reason) => format!("{reason:?}"),
                    Err(error) => format!("{}", error.report().with_locations()),
                });
            }
            RdpOutputEvent::DesktopSize(size) => {
                self.remote_size = (size.width, size.height);
            }
            RdpOutputEvent::DisplayResizeFallback(reason) => {
                self.resize_fallback = true;
                self.status = format!("Resize unavailable: {reason:?}");
            }
            RdpOutputEvent::PointerHidden => self.cursor_visible = false,
            RdpOutputEvent::PointerDefault => {
                // Back to the default pointer: the shape sent before is of no use any more.
                self.pointer = None;
                self.cursor_visible = true;
            }
            RdpOutputEvent::PointerBitmap(pointer) => {
                self.cursor_visible = true;
                self.pointer = PointerShape::new(
                    ctx,
                    (pointer.width, pointer.height),
                    (pointer.hotspot_x, pointer.hotspot_y),
                    &pointer.bitmap_data,
                );
            }
            _ => {}
        }
    }

    fn ingest_image(&mut self, ctx: &egui::Context, buffer: Vec<u32>, width: u16, height: u16) {
        if width == 0 || height == 0 {
            return;
        }
        let expected = usize::from(width) * usize::from(height);
        if buffer.len() != expected {
            tracing::warn!(
                actual = buffer.len(),
                expected,
                "Ignoring a malformed framebuffer"
            );
            return;
        }

        let image = color_image(&buffer, usize::from(width), usize::from(height));

        self.last_frame = Some(RawFrame {
            buffer,
            width,
            height,
        });
        self.remote_size = (width, height);
        if let Some(texture) = &mut self.texture {
            texture.set(image, TextureOptions::LINEAR);
        } else {
            self.texture =
                Some(ctx.load_texture("ferrite-rdp-frame", image, TextureOptions::LINEAR));
        }
    }

    /// A changed region of the desktop: only those pixels are copied into the frame and
    /// sent to the texture, instead of converting and uploading the whole picture.
    fn ingest_desktop_update(&mut self, ctx: &egui::Context, update: DesktopUpdate) {
        let (pixels, width, height, region) = update.into_parts();
        let frame_width = usize::from(width.get());
        let frame_height = usize::from(height.get());
        let left = usize::from(region.left);
        let top = usize::from(region.top);
        let right = usize::from(region.right);
        let bottom = usize::from(region.bottom);
        if frame_width == 0
            || frame_height == 0
            || left > right
            || top > bottom
            || right >= frame_width
            || bottom >= frame_height
        {
            tracing::warn!("Ignoring a desktop update outside the framebuffer");
            return;
        }
        let region_width = right - left + 1;
        let region_height = bottom - top + 1;
        if pixels.len() != region_width * region_height {
            tracing::warn!(
                actual = pixels.len(),
                expected = region_width * region_height,
                "Ignoring a malformed desktop update"
            );
            return;
        }

        let resized = self.last_frame.as_ref().is_none_or(|frame| {
            usize::from(frame.width) != frame_width || usize::from(frame.height) != frame_height
        });
        if resized {
            self.last_frame = Some(RawFrame {
                buffer: vec![0; frame_width * frame_height],
                width: width.get(),
                height: height.get(),
            });
        }
        let frame = self.last_frame.as_mut().expect("frame set above");
        frame.apply_region(&pixels, left, top, region_width, region_height);
        self.remote_size = (width.get(), height.get());

        if resized || self.texture.is_none() {
            let image = color_image(&frame.buffer, frame_width, frame_height);
            if let Some(texture) = &mut self.texture {
                texture.set(image, TextureOptions::LINEAR);
            } else {
                self.texture =
                    Some(ctx.load_texture("ferrite-rdp-frame", image, TextureOptions::LINEAR));
            }
        } else if let Some(texture) = &mut self.texture {
            let image = egui::ColorImage::new(
                [region_width, region_height],
                pixels.iter().map(pixel_color).collect(),
            );
            texture.set_partial([left, top], image, TextureOptions::LINEAR);
        }
    }

    fn process_input(&mut self, ctx: &egui::Context, image_rect: Rect, hovered: bool) {
        let (events, modifiers) = ctx.input(|input| (input.events.clone(), input.modifiers));
        if self.keyboard_capture {
            self.update_modifiers(modifiers);
        }

        let mut operations = Vec::new();
        let mut button_down_now = false;
        // The key of the clipboard shortcut the window reported in place of key presses.
        let mut shortcut = None;

        for event in events {
            match event {
                egui::Event::Key {
                    key,
                    physical_key,
                    pressed,
                    ..
                } => {
                    if !self.keyboard_capture || keymap::is_modifier(key) {
                        continue;
                    }
                    let Some(scancode) = keymap::scancode(physical_key.unwrap_or(key)) else {
                        continue;
                    };
                    operations.push(if pressed {
                        Operation::KeyPressed(scancode)
                    } else {
                        Operation::KeyReleased(scancode)
                    });
                }
                // The window keeps the clipboard shortcuts to itself: it sends these events
                // instead of the keys. The session gets the keys back, with Ctrl held.
                egui::Event::Copy => shortcut = keymap::scancode(egui::Key::C),
                egui::Event::Cut => shortcut = keymap::scancode(egui::Key::X),
                egui::Event::Paste(_) | egui::Event::PasteImage(_) => {
                    shortcut = keymap::scancode(egui::Key::V);
                }
                egui::Event::PointerMoved(pos) => {
                    if (image_rect.contains(pos) || self.mouse_down)
                        && let Some(position) = self.to_remote(pos, image_rect)
                    {
                        operations.push(Operation::MouseMove(position));
                    }
                }
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    ..
                } => {
                    let inside = image_rect.contains(pos);
                    if (inside || self.mouse_down)
                        && let (Some(position), Some(button)) =
                            (self.to_remote(pos, image_rect), map_mouse_button(button))
                    {
                        operations.push(Operation::MouseMove(position));
                        operations.push(if pressed {
                            button_down_now = true;
                            Operation::MouseButtonPressed(button)
                        } else {
                            Operation::MouseButtonReleased(button)
                        });
                    }
                }
                egui::Event::MouseWheel { unit, delta, .. } => {
                    let pointer_inside = ctx
                        .input(|input| input.pointer.interact_pos())
                        .is_some_and(|pos| image_rect.contains(pos));
                    if !(pointer_inside || hovered) || self.ended.is_some() {
                        continue;
                    }
                    let factor = match unit {
                        egui::MouseWheelUnit::Line => 100.0,
                        egui::MouseWheelUnit::Page => 120.0,
                        egui::MouseWheelUnit::Point => 1.0,
                    };
                    for (is_vertical, value) in [(true, delta.y), (false, delta.x)] {
                        let units = (value * factor).round();
                        if units.abs() >= 1.0 {
                            operations.push(Operation::WheelRotations(WheelRotations {
                                is_vertical,
                                rotation_units: units as i16,
                            }));
                        }
                    }
                }
                egui::Event::WindowFocused(false) => {
                    self.release_remote_input();
                }
                egui::Event::PointerGone if self.mouse_down => {
                    self.release_remote_input();
                }
                _ => {}
            }
        }

        let had_press = operations.iter().any(|operation| {
            matches!(
                operation,
                Operation::MouseButtonPressed(_) | Operation::KeyPressed(_)
            )
        });
        if button_down_now {
            self.mouse_down = true;
        } else if self.mouse_down && !had_press {
            let any_button_still_down = ctx.input(|input| input.pointer.any_down());
            if !any_button_still_down {
                self.mouse_down = false;
            }
        }

        // The shortcut goes to the session only while the session holds Ctrl for it: Cmd
        // counts, when the settings map it onto Ctrl. With nothing held, it is a shortcut
        // of this computer and stays here.
        if let (true, Some(key)) = (self.remote_modifiers.ctrl, shortcut) {
            operations.push(Operation::KeyPressed(key));
            operations.push(Operation::KeyReleased(key));
        }
        self.send_operations(operations);
    }

    fn update_modifiers(&mut self, modifiers: egui::Modifiers) {
        let want_ctrl = modifiers.ctrl
            || (cfg!(target_os = "macos") && self.map_cmd_to_ctrl && modifiers.mac_cmd);
        let want_logo = if cfg!(target_os = "macos") && self.map_cmd_to_ctrl {
            false
        } else {
            modifiers.mac_cmd
        };
        let want = RemoteModifiers {
            shift: modifiers.shift,
            ctrl: want_ctrl,
            alt: modifiers.alt,
            logo: want_logo,
        };
        if want == self.remote_modifiers {
            return;
        }

        const SHIFT: Scancode = Scancode::from_u8(false, 0x2A);
        const CONTROL: Scancode = Scancode::from_u8(false, 0x1D);
        const ALT: Scancode = Scancode::from_u8(false, 0x38);
        const LOGO: Scancode = Scancode::from_u8(true, 0x5B);

        let mut operations = Vec::new();
        for (was, now, scancode) in [
            (self.remote_modifiers.shift, want.shift, SHIFT),
            (self.remote_modifiers.ctrl, want.ctrl, CONTROL),
            (self.remote_modifiers.alt, want.alt, ALT),
            (self.remote_modifiers.logo, want.logo, LOGO),
        ] {
            if was != now {
                operations.push(if now {
                    Operation::KeyPressed(scancode)
                } else {
                    Operation::KeyReleased(scancode)
                });
            }
        }
        self.remote_modifiers = want;
        self.send_operations(operations);
    }

    fn send_operations(&mut self, operations: Vec<Operation>) {
        if operations.is_empty() || self.ended.is_some() {
            return;
        }
        let events: SmallVec<[ironrdp::pdu::input::fast_path::FastPathInputEvent; 2]> =
            self.input_database.apply(operations);
        if !events.is_empty()
            && let Err(error) = self.input.try_send(RdpInputEvent::FastPath(events))
        {
            tracing::debug!(%error, "Dropping input because the session queue is full");
        }
    }

    fn release_remote_input(&mut self) {
        let events = self.input_database.release_all();
        self.remote_modifiers = RemoteModifiers::default();
        self.mouse_down = false;
        if !events.is_empty() {
            let _ = self.input.try_send(RdpInputEvent::FastPath(events));
        }
    }

    fn to_remote(&self, pos: Pos2, rect: Rect) -> Option<MousePosition> {
        let (width, height) = self.remote_size;
        if width == 0 || height == 0 || rect.width() <= 0.0 || rect.height() <= 0.0 {
            return None;
        }
        let x = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
        let y = ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        Some(MousePosition {
            x: (x * f32::from(width.saturating_sub(1))).round() as u16,
            y: (y * f32::from(height.saturating_sub(1))).round() as u16,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.input.request_close();
    }
}

/// The colour of a `0x00RRGGBB` framebuffer pixel.
fn pixel_color(pixel: &u32) -> Color32 {
    Color32::from_rgb(
        ((pixel >> 16) & 0xff) as u8,
        ((pixel >> 8) & 0xff) as u8,
        (pixel & 0xff) as u8,
    )
}

/// A full framebuffer as an egui image.
fn color_image(buffer: &[u32], width: usize, height: usize) -> egui::ColorImage {
    egui::ColorImage::new([width, height], buffer.iter().map(pixel_color).collect())
}

fn build_config(
    entry: &Connection,
    password: &str,
    settings: &Settings,
    scale_factor: u32,
) -> Result<ironrdp::client::config::Config> {
    ensure!(!entry.host.trim().is_empty(), "server address is not set");
    ensure!(entry.port != 0, "server port is not set");

    let (username, domain) = normalize_credentials(&entry.username, &entry.domain);
    let mut builder = ConfigBuilder::new()
        .with_destination(Destination::from_parts(entry.host.trim(), entry.port))
        .with_username(username)
        .with_password(password.to_owned())
        .with_client_name("Ferrite RDP")
        .with_client_build(client_build())
        .with_client_dir("C:\\Windows\\System32\\mstscax.dll")
        .with_platform(current_platform())
        .with_desktop_width(entry.desktop_width)
        .with_desktop_height(entry.desktop_height)
        .with_desktop_scale_factor(scale_factor)
        .with_autologon(true)
        .with_compression(true)
        // A quiet RDP session can otherwise be dropped by an idle policy or a NAT timeout.
        // The client sends a harmless mouse move at the same remote position every 30 s.
        .with_input_keepalive_interval(Duration::from_secs(30))
        // Opens Display Control, with which the server changes the session resolution when
        // the window is resized, without reconnecting. Only a dynamic connection resizes;
        // a fixed one keeps the bitmap updates it always used.
        .with_graphics_pipeline(entry.display_mode == DisplayMode::Dynamic)
        .with_clipboard(if settings.clipboard_enabled {
            ClipboardType::Enable
        } else {
            ClipboardType::Disable
        })
        .with_certificate_validation(if entry.allow_invalid_cert {
            CertificateValidation::DangerouslyAcceptInvalidCertificate
        } else {
            CertificateValidation::Strict
        });

    if !domain.is_empty() {
        builder = builder.with_domain(domain);
    }

    builder
        .build()
        .context("could not build the RDP parameters")
}

fn client_build() -> u32 {
    let mut parts = env!("CARGO_PKG_VERSION").split('.');
    let major = parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    let minor = parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|part| part.parse::<u32>().ok())
        .unwrap_or(0);
    major.saturating_mul(100) + minor.saturating_mul(10) + patch
}

fn current_platform() -> MajorPlatformType {
    if cfg!(windows) {
        MajorPlatformType::WINDOWS
    } else if cfg!(target_os = "macos") {
        MajorPlatformType::MACINTOSH
    } else {
        MajorPlatformType::UNIX
    }
}

fn normalize_credentials(username: &str, domain: &str) -> (String, String) {
    let username = username.trim();
    let domain = domain.trim();
    if let Some((user_domain, user)) = username.split_once('\\') {
        let domain = if domain.is_empty() {
            user_domain
        } else {
            domain
        };
        return (user.trim().to_owned(), domain.trim().to_owned());
    }
    (username.to_owned(), domain.to_owned())
}

fn map_mouse_button(button: egui::PointerButton) -> Option<MouseButton> {
    Some(match button {
        egui::PointerButton::Primary => MouseButton::Left,
        egui::PointerButton::Secondary => MouseButton::Right,
        egui::PointerButton::Middle => MouseButton::Middle,
        egui::PointerButton::Extra1 => MouseButton::X1,
        egui::PointerButton::Extra2 => MouseButton::X2,
    })
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug)]
struct NativeClipboardProxy {
    input: RdpInputSender,
}

#[cfg(any(target_os = "macos", windows))]
impl NativeClipboardProxy {
    fn new(input: RdpInputSender) -> Self {
        Self { input }
    }
}

#[cfg(any(target_os = "macos", windows))]
impl ClipboardMessageProxy for NativeClipboardProxy {
    fn send_clipboard_message(&self, message: ClipboardMessage) {
        if let Err(error) = self.input.send_clipboard(message) {
            tracing::warn!(%error, "Unable to deliver a clipboard message to the RDP session");
        }
    }
}

#[cfg(target_os = "macos")]
fn attach_native_clipboard(
    client: RdpClient,
    input: &RdpInputSender,
    ctx: &egui::Context,
) -> (RdpClient, Option<NativeClipboard>, String) {
    let wake_ctx = ctx.clone();
    match ironrdp_cliprdr_native::MacClipboard::new_with_wake(
        NativeClipboardProxy::new(input.clone()),
        move || wake_ctx.request_repaint(),
    ) {
        Ok(clipboard) => (
            client.with_cliprdr_backend_factory(clipboard.backend_factory()),
            Some(clipboard),
            "text, images, files".to_owned(),
        ),
        Err(error) => (
            client.with_cliprdr_backend_factory(StubClipboard::new().backend_factory()),
            None,
            format!("unavailable: {error}"),
        ),
    }
}

#[cfg(windows)]
fn attach_native_clipboard(
    client: RdpClient,
    input: &RdpInputSender,
    _ctx: &egui::Context,
) -> (RdpClient, Option<NativeClipboard>, String) {
    match ironrdp_cliprdr_native::WinClipboard::with_file_transfer(
        NativeClipboardProxy::new(input.clone()),
        true,
    ) {
        Ok(clipboard) => (
            client.with_cliprdr_backend_factory(clipboard.backend_factory()),
            Some(clipboard),
            "text, images, files".to_owned(),
        ),
        Err(error) => (
            client.with_cliprdr_backend_factory(StubClipboard::new().backend_factory()),
            None,
            format!("unavailable: {error}"),
        ),
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn attach_native_clipboard(
    client: RdpClient,
    _input: &RdpInputSender,
    _ctx: &egui::Context,
) -> (RdpClient, Option<NativeClipboard>, String) {
    (
        client,
        None,
        "system clipboard (text and images)".to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    use crate::rdptest::{CLIPBOARD_LOCK, FileRead, RemoteFile, TestPasteboard, TestServer};
    use crate::rdptest::{
        INITIAL_SIZE, POINTER_HOTSPOT, SQUARE_RGB, shows_the_square, start_pipeline_reset_server,
        start_test_server,
    };
    use ironrdp::session::{GracefulDisconnectReason, SessionErrorExt as _};

    /// Collects the messages the macOS clipboard bridge sends for the session.
    #[cfg(target_os = "macos")]
    #[derive(Debug)]
    struct ClipboardRecorder(mpsc::Sender<ClipboardMessage>);

    #[cfg(target_os = "macos")]
    impl ClipboardMessageProxy for ClipboardRecorder {
        fn send_clipboard_message(&self, message: ClipboardMessage) {
            let _ = self.0.send(message);
        }
    }

    /// A connection to the test server that accepts its self-signed certificate.
    fn test_entry(port: u16) -> Connection {
        Connection {
            host: "127.0.0.1".to_owned(),
            port,
            username: "user".to_owned(),
            allow_invalid_cert: true,
            ..Connection::default()
        }
    }

    fn test_settings() -> Settings {
        Settings {
            clipboard_enabled: false,
            ..Settings::default()
        }
    }

    /// Polls the session for `duration`, or until it ends.
    fn poll_for(session: &mut Session, ctx: &egui::Context, duration: Duration) {
        let deadline = Instant::now() + duration;
        while session.is_active() && Instant::now() < deadline {
            session.poll(ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Polls the session until `done` holds or 20 seconds pass; says whether it held.
    fn wait_for(
        session: &mut Session,
        ctx: &egui::Context,
        done: impl Fn(&Session) -> bool,
    ) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while session.is_active() && Instant::now() < deadline && !done(session) {
            session.poll(ctx);
            std::thread::sleep(Duration::from_millis(20));
        }
        done(session)
    }

    #[test]
    fn connects_and_receives_a_frame() {
        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        let size = (INITIAL_SIZE.width, INITIAL_SIZE.height);
        assert!(
            wait_for(&mut session, &ctx, |session| session.connected
                && shows_the_square(session, size)),
            "session ended: {:?}",
            session.ended
        );
        // Through the graphics pipeline, the way a Windows server sends frames to this client.
        assert!(server.graphics_negotiated());

        let preview = server.certificates.path().join("preview.png");
        assert!(session.save_preview(&preview).expect("preview"));
        let metadata = fs::metadata(&preview).expect("preview metadata");
        assert!(metadata.len() > 100);
    }

    #[test]
    fn resize_changes_the_remote_resolution_without_reconnecting() {
        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        assert!(
            wait_for(&mut session, &ctx, |session| shows_the_square(
                session,
                (INITIAL_SIZE.width, INITIAL_SIZE.height)
            )),
            "session ended: {:?}",
            session.ended
        );

        // What the session window asks when its canvas gets another size.
        session.request_resize(1024, 768, 100);

        // The same session shows its picture again at the new size.
        assert!(
            wait_for(&mut session, &ctx, |session| shows_the_square(
                session,
                (1024, 768)
            )),
            "frame {:?}, pixel {:?}, status {:?}, ended {:?}",
            session.frame_size(),
            session.frame_pixel(10, 10),
            session.status,
            session.ended
        );
        assert!(session.is_active());
        assert!(session.connected);
        assert!(!session.resize_fallback, "{}", session.status);
        assert_eq!(server.requested_sizes().last(), Some(&(1024, 768)));
    }

    /// Windows applies a layout by restarting the graphics pipeline alone and sends no
    /// Deactivation-Reactivation Sequence. The client gives a resize three seconds to be
    /// confirmed before it reconnects with the new size, so the check outlasts that.
    #[test]
    fn resizes_when_the_server_restarts_the_pipeline_alone() {
        let server = start_pipeline_reset_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        assert!(
            wait_for(&mut session, &ctx, |session| shows_the_square(
                session,
                (INITIAL_SIZE.width, INITIAL_SIZE.height)
            )),
            "session ended: {:?}",
            session.ended
        );

        session.request_resize(1024, 768, 100);
        assert!(
            wait_for(&mut session, &ctx, |session| shows_the_square(
                session,
                (1024, 768)
            )),
            "frame {:?}, status {:?}",
            session.frame_size(),
            session.status
        );
        poll_for(&mut session, &ctx, Duration::from_millis(3500));
        assert!(session.is_active(), "{:?}", session.ended);
        assert!(!session.resize_fallback, "{}", session.status);

        // The session still takes the next size: no reconnect closed the door.
        session.request_resize(1280, 900, 100);
        assert!(
            wait_for(&mut session, &ctx, |session| shows_the_square(
                session,
                (1280, 900)
            )),
            "frame {:?}, status {:?}",
            session.frame_size(),
            session.status
        );
        assert_eq!(server.requested_sizes(), vec![(1024, 768), (1280, 900)]);
    }

    #[test]
    fn fixed_resolution_connections_keep_the_bitmap_updates() {
        let server = start_test_server();
        let entry = Connection {
            display_mode: DisplayMode::Fixed,
            desktop_width: 1280,
            desktop_height: 720,
            ..test_entry(server.port())
        };
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        assert!(
            wait_for(&mut session, &ctx, |session| session.connected
                && session.frame_pixel(500, 500).is_some()),
            "session ended: {:?}",
            session.ended
        );
        // No pipeline for a connection that never changes its size.
        assert!(!server.graphics_negotiated());
        assert_eq!(
            session.frame_size(),
            Some((INITIAL_SIZE.width, INITIAL_SIZE.height))
        );
        // RemoteFX rounds the colors a little.
        let [square, corner] = [session.frame_pixel(10, 10), session.frame_pixel(500, 500)];
        let square = square.expect("a pixel of the square");
        assert!(
            square
                .0
                .abs_diff(SQUARE_RGB.0)
                .max(square.1.abs_diff(SQUARE_RGB.1))
                .max(square.2.abs_diff(SQUARE_RGB.2))
                <= 8,
            "{square:?}"
        );
        assert_eq!(corner, Some((0, 0, 0)));
    }

    #[test]
    fn failed_connection_is_reported() {
        let entry = Connection {
            host: "127.0.0.1".to_owned(),
            port: 9,
            username: "user".to_owned(),
            ..Connection::default()
        };
        let settings = Settings {
            clipboard_enabled: false,
            ..Settings::default()
        };
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "secret", &settings, &ctx).expect("session");
        let deadline = Instant::now() + Duration::from_secs(15);
        while session.is_active() && Instant::now() < deadline {
            session.poll(&ctx);
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!session.is_active(), "connection attempt did not finish");
        assert!(session.ended.is_some());
    }

    #[test]
    fn builds_strict_config_for_entry() {
        let entry = Connection {
            host: "127.0.0.1".to_owned(),
            username: "CONTOSO\\alice".to_owned(),
            ..Connection::default()
        };
        let config = build_config(&entry, "secret", &Settings::default(), 100).expect("config");
        assert_eq!(config.destination().name(), "127.0.0.1");
        assert_eq!(config.destination().port(), 3389);
        assert_eq!(
            config.input_keepalive_interval(),
            Some(Duration::from_secs(30))
        );
        // Without the graphics pipeline, real servers offer no Display Control.
        assert!(config.connector().support_dyn_vc_gfx_protocol);
        let fixed = build_config(
            &Connection {
                display_mode: DisplayMode::Fixed,
                ..entry.clone()
            },
            "secret",
            &Settings::default(),
            100,
        )
        .expect("config");
        assert!(!fixed.connector().support_dyn_vc_gfx_protocol);
        assert_eq!(
            config.certificate_validation(),
            CertificateValidation::Strict
        );
    }

    #[test]
    fn splits_domain_from_username() {
        assert_eq!(
            normalize_credentials("CONTOSO\\alice", ""),
            ("alice".to_owned(), "CONTOSO".to_owned())
        );
        assert_eq!(
            normalize_credentials("alice", "CONTOSO"),
            ("alice".to_owned(), "CONTOSO".to_owned())
        );
        assert_eq!(
            normalize_credentials("CONTOSO\\alice", "FABRIKAM"),
            ("alice".to_owned(), "FABRIKAM".to_owned())
        );
        assert_eq!(
            normalize_credentials("alice@contoso.com", ""),
            ("alice@contoso.com".to_owned(), String::new())
        );
    }

    /// A session that ends because the server or the user closed it is not a failure: its
    /// window goes without a word. A lost connection is a failure, and the window stays.
    #[test]
    fn only_a_session_closed_the_proper_way_is_not_a_failure() {
        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");

        session.handle_output_event(
            RdpOutputEvent::Terminated(Ok(GracefulDisconnectReason::ServerInitiated)),
            &ctx,
        );
        assert!(session.ended_gracefully, "{:?}", session.ended);

        session.handle_output_event(
            RdpOutputEvent::Terminated(Err(ironrdp::session::SessionError::general(
                "connection lost",
            ))),
            &ctx,
        );
        assert!(!session.ended_gracefully, "{:?}", session.ended);

        session.handle_output_event(
            RdpOutputEvent::Terminated(Ok(GracefulDisconnectReason::UserInitiated)),
            &ctx,
        );
        assert!(session.ended_gracefully, "{:?}", session.ended);
    }

    /// The server sends the shape of its pointer, on both kinds of server, and again after
    /// the session changes size. The shape is kept, with its hot spot.
    #[test]
    fn the_pointer_shape_the_session_sends_survives_a_resize() {
        for start in [start_test_server, start_pipeline_reset_server] {
            let server = start();
            let entry = test_entry(server.port());
            let ctx = egui::Context::default();
            let mut session =
                Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
            assert!(
                wait_for(&mut session, &ctx, |session| session
                    .pointer_shape()
                    .is_some()),
                "the pointer never came, ended: {:?}",
                session.ended
            );
            assert!(session.pointer_is_drawn());
            assert_eq!(session.pointer_shape(), Some(((32, 32), POINTER_HOTSPOT)));

            // One remote pixel is as large as the picture makes it; the hot spot, three
            // pixels from the left and two from the top, sits under the pointer.
            let picture = Rect::from_min_size(pos2(100.0, 100.0), vec2(960.0, 540.0));
            assert_eq!(
                session.pointer_rect(pos2(300.0, 200.0), picture),
                Some(Rect::from_min_size(pos2(298.5, 199.0), vec2(16.0, 16.0)))
            );

            // The session hides its pointer, then changes size and shows the pointer again.
            session.handle_output_event(RdpOutputEvent::PointerHidden, &ctx);
            assert!(!session.pointer_is_drawn());
            session.request_resize(1024, 768, 100);
            assert!(
                wait_for(&mut session, &ctx, |session| shows_the_square(
                    session,
                    (1024, 768)
                ) && session
                    .pointer_is_drawn()),
                "frame {:?}, pointer {:?}, ended {:?}",
                session.frame_size(),
                session.pointer_shape(),
                session.ended
            );
            assert_eq!(session.pointer_shape(), Some(((32, 32), POINTER_HOTSPOT)));

            // Back to the default pointer: nothing of the old shape is drawn any more.
            session.handle_output_event(RdpOutputEvent::PointerDefault, &ctx);
            assert_eq!(session.pointer_shape(), None);
            assert!(!session.pointer_is_drawn());
        }
    }

    /// A folder larger than the old 1000-entry cap is offered to the session whole instead of
    /// failing the copy: `node_modules`-sized trees are ordinary, not an edge case.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_beyond_the_old_entry_limit_is_offered_whole() {
        let directory = tempfile::tempdir().expect("temporary directory");
        let folder = directory.path().join("node_modules");
        fs::create_dir_all(folder.join("nested")).expect("create the folder tree");
        for index in 0..1_500 {
            fs::write(folder.join(format!("file-{index}")), []).expect("create a file");
        }

        let (sender, receiver) = mpsc::channel();
        let mut clipboard = ironrdp_cliprdr_native::macos_test_support::ClipboardHarness::new(
            ClipboardRecorder(sender),
        );
        assert!(clipboard.advertise_files(std::slice::from_ref(&folder)));

        // The folder, the nested folder, and every file: 1 502 entries.
        match receiver.try_recv().expect("the file offer") {
            ClipboardMessage::SendInitiateFileCopy(files) => assert_eq!(files.len(), 1_502),
            _ => panic!("expected a file offer, not an error"),
        }
    }

    /// The receiving side accepts every list the macOS bridge can offer. The bridge offers up
    /// to 200 000 entries and `runtime` is 117 000; the library's own decoder used to stop at
    /// 100 000, so a receiver rejected a list the sender had assembled correctly. A receiver
    /// bound below the sender's is a silent dead end, so this test keeps the two in step.
    #[test]
    fn a_file_list_beyond_the_old_library_limit_is_decoded_whole() {
        use ironrdp::cliprdr::pdu::{FileDescriptor, OwnedFormatDataResponse, PackedFileList};

        const ENTRIES: usize = 100_001;
        let list = PackedFileList {
            files: (0..ENTRIES)
                .map(|index| FileDescriptor::new(format!("file-{index}.txt")))
                .collect(),
        };
        let response = OwnedFormatDataResponse::new_file_list(&list).expect("encode the list");
        let decoded: PackedFileList =
            ironrdp::pdu::decode(response.data()).expect("decode the list");
        assert_eq!(decoded.files.len(), ENTRIES);
    }

    /// A transfer already under way keeps being served after the window loses focus; only new
    /// local copies wait for the focus.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_file_request_is_served_while_the_window_is_inactive() {
        use ironrdp::cliprdr::pdu::{FileContentsFlags, FileContentsRequest};

        let directory = tempfile::tempdir().expect("temporary directory");
        let file = directory.path().join("data.bin");
        fs::write(&file, b"hello").expect("create a file");

        let (sender, receiver) = mpsc::channel();
        let mut clipboard = ironrdp_cliprdr_native::macos_test_support::ClipboardHarness::new(
            ClipboardRecorder(sender),
        );
        assert!(clipboard.advertise_files(std::slice::from_ref(&file)));
        let _offer = receiver.try_recv().expect("the file offer");

        clipboard.set_announce_while_active(false);
        clipboard.deliver_local_file_request(FileContentsRequest {
            stream_id: 7,
            index: 0,
            flags: FileContentsFlags::RANGE,
            position: 0,
            requested_size: 5,
            data_id: None,
        });

        match receiver.try_recv().expect("the file contents") {
            ClipboardMessage::SendFileContentsResponse(response) => {
                assert_eq!(response.data(), b"hello");
            }
            _ => panic!("expected file contents while the window is inactive"),
        }
    }

    /// Settings with the clipboard on, as a session has them by default.
    #[cfg(target_os = "macos")]
    fn clipboard_settings() -> Settings {
        Settings {
            clipboard_enabled: true,
            ..Settings::default()
        }
    }

    /// Writes a folder `name` under `root` with each of `files` at its path inside it, and
    /// returns the folder.
    #[cfg(target_os = "macos")]
    fn write_folder(root: &Path, name: &str, files: &[(&str, &[u8])]) -> std::path::PathBuf {
        let folder = root.join(name);
        for (path, contents) in files {
            let file = folder.join(path);
            fs::create_dir_all(file.parent().expect("a parent folder"))
                .expect("create the folder tree");
            fs::write(file, contents).expect("create a file");
        }
        folder
    }

    /// A file of a list the client offered, as the server sees it: `path` is its place in the
    /// list, and zero means a folder.
    #[cfg(target_os = "macos")]
    fn remote_file(path: &str, size: u64) -> RemoteFile {
        RemoteFile {
            path: path.to_owned(),
            is_directory: size == 0,
            size,
        }
    }

    /// Pastes the file list the client announced last and reads one file of it, as Explorer
    /// copies a pasted folder: the list, then the size of a file, then its bytes. `list` is what
    /// the server must see; `file` is the place in it of the file to read, whose bytes are `bytes`.
    #[cfg(target_os = "macos")]
    fn paste_and_read(
        session: &mut Session,
        ctx: &egui::Context,
        stand: &TestServer,
        list: &[RemoteFile],
        file: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let pasted_before = stand.pasted_lists().len();
        if !stand.paste_file_list() {
            return Err("the server has no file list to paste".to_owned());
        }
        let arrived = |_: &Session| stand.pasted_lists().len() > pasted_before;
        if !wait_for(session, ctx, arrived) {
            return Err(format!(
                "the file list did not arrive, ended: {:?}",
                session.ended
            ));
        }
        let pasted = stand.pasted_lists().pop().expect("the pasted list");
        if pasted != list {
            return Err(format!("the file list came as {pasted:?}"));
        }
        let index = list
            .iter()
            .position(|entry| entry.path == file)
            .expect("the file is in the list");

        let Some(size) = stand.file_size(index) else {
            return Err("the server could not ask for a file size".to_owned());
        };
        if !wait_for(session, ctx, |_| stand.file_contents(size).is_some()) {
            return Err("the file size did not arrive".to_owned());
        }
        let size_came = stand.file_contents(size);
        if size_came != Some(FileRead::Size(bytes.len() as u64)) {
            return Err(format!("the file size came as {size_came:?}"));
        }

        let Some(read) = stand.file_bytes(index, 0, bytes.len() as u32) else {
            return Err("the server could not ask for file bytes".to_owned());
        };
        if !wait_for(session, ctx, |_| stand.file_contents(read).is_some()) {
            return Err("the file bytes did not arrive".to_owned());
        }
        let read_came = stand.file_contents(read);
        if read_came != Some(FileRead::Bytes(bytes.to_vec())) {
            return Err(format!("the file bytes came as {read_came:?}"));
        }
        if !session.is_active() {
            return Err(format!("the session ended: {:?}", session.ended));
        }
        Ok(())
    }

    /// Files reach the remote clipboard whether they were copied before the session started or
    /// while it runs, and the remote reads them after a paste.
    ///
    /// Files on the clipboard when the session starts must stay out of the answer that
    /// initializes the clipboard channel: the client drops a file message until the channel is
    /// ready, so an offer there left the channel dead for the whole session — no files and no
    /// text, either way. A copy made while the session runs, in Finder with the session window
    /// out of focus, is announced when the window takes the focus.
    #[cfg(target_os = "macos")]
    #[test]
    fn files_copied_before_or_during_the_session_reach_the_remote_clipboard() {
        let _serialized = CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let directory = tempfile::tempdir().expect("temporary directory");
        let payload = write_folder(
            directory.path(),
            "payload",
            &[("top.txt", b"top"), ("nested/deep.txt", b"deep")],
        );
        let payload_list = [
            remote_file("payload", 0),
            remote_file("payload\\nested", 0),
            remote_file("payload\\nested\\deep.txt", 4),
            remote_file("payload\\top.txt", 3),
        ];

        let stand = start_test_server();
        // The user copied a folder before the session started.
        let mut pasteboard = TestPasteboard::install(std::slice::from_ref(&payload));
        let ctx = egui::Context::default();
        let mut session = Session::start(
            &test_entry(stand.port()),
            "pass",
            &clipboard_settings(),
            &ctx,
        )
        .expect("session");

        // The files are announced on their own: the clipboard did not change after connecting.
        assert!(
            wait_for(&mut session, &ctx, |_| stand.file_lists() == 1),
            "files announced: {}, format lists: {}, ended: {:?}",
            stand.file_lists(),
            stand.format_lists(),
            session.ended
        );
        // The answer that initialized the channel, then the file list.
        assert_eq!(stand.format_lists(), 2);
        assert!(
            stand.pasted_lists().is_empty(),
            "nothing is read before a paste"
        );
        paste_and_read(
            &mut session,
            &ctx,
            &stand,
            &payload_list,
            "payload\\nested\\deep.txt",
            b"deep",
        )
        .expect("paste and read the folder copied before the session");

        // The user copies another folder in Finder, with the session window out of focus.
        let notes = write_folder(directory.path(), "notes", &[("readme.txt", b"read me")]);
        session.set_clipboard_active(false);
        pasteboard.replace(std::slice::from_ref(&notes));
        poll_for(&mut session, &ctx, Duration::from_millis(300));
        assert_eq!(
            stand.file_lists(),
            1,
            "announced while the window is inactive"
        );

        // Back in the session window.
        session.set_clipboard_active(true);
        assert!(
            wait_for(&mut session, &ctx, |_| stand.file_lists() == 2),
            "files announced: {}, ended: {:?}",
            stand.file_lists(),
            session.ended
        );
        assert_eq!(stand.format_lists(), 3);
        paste_and_read(
            &mut session,
            &ctx,
            &stand,
            &[remote_file("notes", 0), remote_file("notes\\readme.txt", 7)],
            "notes\\readme.txt",
            b"read me",
        )
        .expect("paste and read the folder copied during the session");
    }

    #[test]
    fn partial_desktop_update_changes_only_its_region() {
        let mut frame = RawFrame {
            buffer: vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12],
            width: 4,
            height: 3,
        };
        // A 2x2 region at (1, 1): two rows of the middle and bottom of the picture.
        let changed = [100, 101, 200, 201];
        frame.apply_region(&changed, 1, 1, 2, 2);
        assert_eq!(frame.buffer, [1, 2, 3, 4, 5, 100, 101, 8, 9, 200, 201, 12]);
    }

    #[test]
    fn a_quiet_session_asks_for_no_timer_wakeups() {
        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        assert!(
            wait_for(&mut session, &ctx, |session| session.connected),
            "session ended: {:?}",
            session.ended
        );
        // Events (the session thread, input) wake the window; nothing here needs a timer.
        assert_eq!(session.next_wakeup(), None);

        // A close that is still being waited for needs a look when the wait is over.
        session.disconnect();
        let wait = session
            .next_wakeup()
            .expect("a closing session has a deadline");
        assert!(wait <= FORCE_CLOSE_AFTER, "{wait:?}");
    }

    /// With the clipboard on, a quiet session still has nothing on a timer: the clipboard
    /// bridge wakes the window for remote events, and a local copy is looked at on the
    /// next frame (a focus change or input) instead of repainting the window twice a second.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_quiet_session_with_clipboard_asks_for_no_timer_wakeups() {
        let _serialized = CLIPBOARD_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _pasteboard = TestPasteboard::install(&[]);
        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session =
            Session::start(&entry, "pass", &clipboard_settings(), &ctx).expect("session");
        assert!(
            wait_for(&mut session, &ctx, |session| session.connected),
            "session ended: {:?}",
            session.ended
        );
        assert_eq!(session.next_wakeup(), None);
    }

    #[test]
    fn a_changed_region_reaches_the_frame_and_the_texture() {
        use std::num::NonZeroU16;

        use ironrdp::pdu::geometry::InclusiveRectangle;

        let server = start_test_server();
        let entry = test_entry(server.port());
        let ctx = egui::Context::default();
        let mut session = Session::start(&entry, "pass", &test_settings(), &ctx).expect("session");
        let size = (INITIAL_SIZE.width, INITIAL_SIZE.height);
        assert!(
            wait_for(&mut session, &ctx, |session| session.connected
                && shows_the_square(session, size)),
            "session ended: {:?}",
            session.ended
        );

        let width = NonZeroU16::new(4).expect("width");
        let height = NonZeroU16::new(3).expect("height");
        let full = InclusiveRectangle {
            left: 0,
            top: 0,
            right: 3,
            bottom: 2,
        };
        let first = DesktopUpdate::new(vec![0x0010_2030; 12], width, height, full)
            .expect("full desktop update");
        session.ingest_desktop_update(&ctx, first);
        assert_eq!(session.frame_size(), Some((4, 3)));

        let region = InclusiveRectangle {
            left: 1,
            top: 1,
            right: 2,
            bottom: 2,
        };
        let changed = DesktopUpdate::new(vec![0x0040_5060; 4], width, height, region)
            .expect("partial desktop update");
        session.ingest_desktop_update(&ctx, changed);

        // The region took the new colour; the pixels around it kept the old one.
        assert_eq!(session.frame_pixel(0, 0), Some((16, 32, 48)));
        assert_eq!(session.frame_pixel(1, 1), Some((64, 80, 96)));
        assert_eq!(session.frame_pixel(2, 2), Some((64, 80, 96)));
        assert_eq!(session.frame_pixel(3, 2), Some((16, 32, 48)));
        let texture = session.texture.as_ref().expect("texture");
        assert_eq!(texture.resolution(), [4, 3]);
    }
}
