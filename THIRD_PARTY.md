# Third-party components

Ferrite RDP code is distributed under the **MIT + NO CLAUDE License (MITNC-1.0)** — see `LICENSE` for the full text.
Third-party components keep their own licenses; their terms apply to the respective parts.

Exact dependency versions are pinned in `app/Cargo.lock`.

- **IronRDP** — https://github.com/Devolutions/IronRDP — MIT OR Apache-2.0.
  Used as a git dependency pinned to a commit; three crates (`ironrdp-client`, `ironrdp-cliprdr-native`, `ironrdp-cliprdr`) live as local copies in `app/vendor/` with small patches (README, "Architecture"). The license texts for these copies are `LICENSE-MIT` and `LICENSE-APACHE` in their folders.
- **eframe / egui / epaint** — https://github.com/emilk/egui — MIT OR Apache-2.0.
- **Noto Sans Regular**, **Noto Sans Arabic**, **Noto Sans CJK SC** — SIL Open Font License 1.1; the full text is in `app/assets/NotoSans-LICENSE.txt`.
- Other Rust crates (tokio, rustls, serde, image, arboard, uuid, fs2, sys-locale, core-foundation and others) — under their licenses in `app/Cargo.lock` and their crates.io metadata.

`ironrdp-server` (MIT OR Apache-2.0), `rcgen` (MIT OR Apache-2.0), `async-trait` (MIT OR Apache-2.0) and `tempfile` are used for tests only; they are not part of the release bundle.

Before distributing binaries, generating a full license list (`cargo about`, `cargo deny` or similar) and shipping it with the release is recommended.
