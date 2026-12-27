# Team Fortress Media Manager

A small Windows app for Team Fortress 2 with three tabs:

- **HUDs**: drop in a HUD, click it, and it's the one TF2 uses.
- **Sprays**: drop in a picture or animated GIF and it becomes a TF2 spray.
- **Item decals**: see a picture on the Conscientious Objector, Photo Badge,
  Clan Pride or Flair! in 3D, on each of the nine classes. For Flair!, load up
  to four pictures and drag them between its spots. The Objector and Flair! can
  keep a picture's own colors. TF2 always recolors Photo Badge and Clan Pride.

Written in **Rust**, with [egui](https://github.com/emilk/egui) for the window.

## Building it

1. **Install Rust** from <https://rustup.rs> if you don't have it. If the
   installer offers to install the Visual Studio C++ Build Tools, accept.
   Rust 1.95 or newer is needed. If you already have Rust, run:

       rustup update

2. **Open a terminal in this folder**: in File Explorer, open the folder,
   click the address bar, type `cmd` and press Enter.

3. **Build it**:

       cargo build --release

   The first build downloads the libraries and takes a few minutes. Later ones
   take seconds.

The finished program is `target\release\TeamFortressMediaManager.exe`. It's a
single file, so you can move it anywhere.

While changing the code, `cargo run` builds and starts it in one step, and
`cargo test` runs the tests. The `target` folder is only build output and is
safe to delete.

## Good to know

**HUDs.** The HUD that's on lives in `tf\custom`. The rest are kept in
`Team Fortress 2\HUD Library`, so switching is just a folder move and any edits
you make to a HUD stay with it. Other mods in `tf\custom` are left alone. TF2
only reads that folder while starting, so if you pick a HUD during a game, the
switch happens when you close TF2.

Many HUDs only work fully if their folder has an exact name (`flawhud`, not
`flawhud-master`). The app works out the right name when you add one.

**Sprays.** Saved to `tf\materials\vgui\logos`. TF2 refuses sprays over 512 KB,
so the app picks the largest size that fits. Animated sprays play at 5 frames a
second, which is a TF2 limit.

**Item decals.** The 3D models are read from your own TF2 files. The recoloring
follows Valve's published source code for the Decal Tool. Pictures stay in
memory only and are dropped once you save.

**Conscientious Objector.** "Put on sign" writes your picture to
`tf\custom\userstuff\scripts\items\custom_texture_blend_layers\paper_overlay.png`.
Any picture already there goes to the Recycle Bin. TF2 lays that file over
whatever you give the Decal Tool, so it covers the sign completely. Delete it to
get the plain paper back.

## Where things are in the code

| File | What it does |
| --- | --- |
| `src/ui.rs` | The window |
| `src/worker.rs` | Background thread that does all file work |
| `src/library.rs` | Adding, switching and removing HUDs |
| `src/detect.rs` | Telling HUDs from other mods, and naming their folders |
| `src/archive.rs` | Unpacking .zip, .7z and .rar |
| `src/spray.rs` | Making sprays |
| `src/decal.rs` | The Decal Tool's items, colors and overlays |
| `src/model.rs` | Reading and drawing TF2 models |
| `src/vtf.rs`, `src/vpk.rs` | Valve's texture and archive formats |
| `src/picture.rs` | Loading and fitting pictures |
| `src/steam.rs` | Finding TF2 and checking if it's running |

`.rar` files are unpacked with [rars](https://github.com/bitplane/rars)
(Apache-2.0), which is written in Rust.

The Barlow font is included under the SIL Open Font License (see `assets`).

## Full color on the Objector and Flair!

The Decal Tool recolors whatever it's given, then lays one more file on top for
these two items. The app replaces that file (in `tf/custom/userstuff`) with your
picture and writes a plain white picture for you to choose in the Decal Tool.
For Flair!, press `>>` once in the tool: its second colors turn white into the
shade the app corrects for. The brightest blue comes out at 228 of 255.

The replaced files stay in place and can clash with other decals or mods.
**Clear decal pictures from TF2**, on the Item decals tab, lists them and moves
them to the Recycle Bin.
