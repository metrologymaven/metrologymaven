# video-encode

Turns the frames that Metrology Maven rendered and exported into one AV1 video, and proves the video against them. It is a tool for making the project's own videos: its own workspace, its own lock file, never published, never part of a package, never a dependency of a crate we ship ([D-073](../../decisions/D-073-av1-encoder-closure.md)). The product itself has no video encoder. CI does not build or run this tool.

It needs [`dav1d`](https://code.videolan.org/videolan/dav1d) on the path, a decoder by other people. The encoder is `rav1e` 0.8.1.

```sh
# 1. Render and export with the product.
fid capture render-animation ... --project root:work/part
fid capture export-media --root exports --items all --project root:work/part

# 2. Encode. Writes media.webm and encoding.json, and neither if the check fails.
cargo run --release --locked --manifest-path tools/video-encode/Cargo.toml -- \
  encode --manifest EXPORT/<16 digits>.animation.json --frames EXPORT --fps 30 --out PACKAGE

# 3. Anybody who has the frames can repeat the check. Rendering in a copy of the same project gives the
#    same files; a new project does not, because the legend prints a digest that depends on new IDs.
cargo run --release --locked --manifest-path tools/video-encode/Cargo.toml -- \
  verify --manifest ... --frames EXPORT --media PACKAGE/media.webm --record PACKAGE/encoding.json

cargo test --locked --manifest-path tools/video-encode/Cargo.toml
```

## What the check proves

- Every frame file has the SHA-256 that the frame manifest gives, and the journal of the project names that manifest.
- The video has exactly one picture for every frame, at its time and in order. Every decoded picture is nearer to its own frame than to the frames beside it.
- Every picture is its frame up to the loss of the compression: at least 40 dB peak signal-to-noise ratio over the whole picture, and no 8 by 8 block of brightness that differs by more than 12 of 255 steps on average. The second limit is there for small things. The tests change one digit of a legend in one frame, and the check finds it.

It does not prove that a difference below these limits is absent, and nothing about who ran it. `encoding.json` is a statement until somebody repeats step 3. The encoder settings in it cannot be read back from the video; step 3 checks that they are those of this version of the tool.

The coded bytes may differ on another computer. The record names the file that was made, not a file that everybody will get.
