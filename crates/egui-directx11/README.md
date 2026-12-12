# egui-directx11, vendored

A Direct3D 11 renderer for [egui](https://github.com/emilk/egui), written by Nekomaru as
[egui-directx11](https://github.com/NekomaruQwQ/egui-directx11) 0.13.0 for egui 0.35, vendored
here and upgraded to egui 0.38. Licensed as the original, under either of [MIT](LICENSE-MIT)
or [Apache-2.0](LICENSE-APACHE), at your option.

Changes from 0.13.0:

- Built against egui 0.38.
- A partial texture update copies row by row at the driver's row pitch, where it copied the
  whole image as if rows were packed.
- Vertex positions and clip rectangles apply egui's zoom once: `pixels_per_point` already
  holds it.
- Freed textures go after painting, as egui asks, where they went before it.
- egui 0.38's `Primitive::Clear` clears its rectangle through `ClearView` (Direct3D 11.1).
- An empty whole-texture update drops the texture, where it panicked.
- Textures clamp to their edge, as egui's default asks, where they sampled a white border
  that bled into an image's edge.

The shaders in `shaders/*.bin` are built from `shaders/egui.hlsl` by `compile_shaders.cmd`.
Built with fxc 10.0.26100.0 and 10.0.28000.0, they match the original's byte for byte.

`examples/window.rs` opens a window on winit and egui-winit, renders on a hardware device or,
with `EGUI_D3D11_WARP=1`, on WARP, and draws only when egui asks.
