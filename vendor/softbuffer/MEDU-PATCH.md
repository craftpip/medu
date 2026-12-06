# softbuffer 0.4.8, patched for MĒDU

Unchanged from the crates.io release except `src/backends/wayland/buffer.rs`, which
hands Wayland `Argb8888` buffers instead of `Xrgb8888`. Upstream discards the alpha
channel, so with Slint's software renderer the window's transparent shadow margin
and rounded corners came out black. Slint already writes premultiplied ARGB, which
is what `Argb8888` expects.

Drop this copy (and the `[patch.crates-io]` entry in `Cargo.toml`) once upstream
softbuffer supports transparent Wayland windows and Slint uses that release.
