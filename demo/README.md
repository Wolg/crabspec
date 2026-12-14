# Demo

The GIF in the main README, recorded with [vhs](https://github.com/charmbracelet/vhs) from `demo.tape`.

To re-record: copy this directory somewhere, build crabspec (`cargo build --release`), replace `DEMO_DIR` in `demo.tape` with that directory, make sure `crabspec` and `cargo` are on the tape's `PATH`, and run `vhs demo.tape`. Build the crate once first (`crabspec generate`, `scaffold --handlers`, `handlers`, `cargo build`) so the recording only compiles the crate itself.
