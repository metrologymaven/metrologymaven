# video-encode

Turns the frames that Metrology Maven rendered and exported into one AV1 video, and proves the video against them. It is a tool for making the project's own videos: its own workspace, its own lock file, never published, never part of a package, never a dependency of a crate we ship ([D-073](../../decisions/D-073-av1-encoder-closure.md)). The product itself has no video encoder. CI does not build or run this tool. It decodes a published file with `dav1d` and compares it with the small pictures in `reference.png`.

It needs [`dav1d`](https://code.videolan.org/videolan/dav1d) on the path, a decoder by other people. The encoder is `rav1e` 0.8.1.

```sh
# 1. Render and export with the product.
fid capture render-animation ... --project root:work/part
fid capture export-media --root exports --items all --project root:work/part

# 2. Encode. Writes media.webm, encoding.json and reference.png (every frame in
#    small, 192 by 108 cells, all in one picture), and none of them if the check fails.
cargo run --release --locked --manifest-path tools/video-encode/Cargo.toml -- \
  encode --manifest EXPORT/<16 digits>.animation.json --frames EXPORT --fps 30 --out PACKAGE

# 3. Anybody who has the frames can repeat the check. Rendering again gives the same files on the
#    same graphics adapter and driver, in a new project as well.
cargo run --release --locked --manifest-path tools/video-encode/Cargo.toml -- \
  verify --manifest ... --frames EXPORT --media PACKAGE/media.webm --record PACKAGE/encoding.json

cargo test --locked --manifest-path tools/video-encode/Cargo.toml
```

## What the check proves

- Every frame file has the SHA-256 that the frame manifest gives. Whether a journal names that manifest is not looked at here; the site build checks it.
- The video has exactly one picture for every frame, at its time and in order: every block of the file holds one picture that is shown and nothing else, and the file has not a byte more than this tool writes. Every decoded picture is nearer to its own frame than to the frames beside it.
- Every picture is its frame up to the loss of the compression: at least 40 dB peak signal-to-noise ratio over the whole picture, and in no small block a mean difference above 12 of 255 steps of brightness (8 by 8 pixels), 20 steps of brightness (4 by 4 pixels) or 8 steps of either colour (8 by 8 pixels). The tests change one digit of a legend in one frame, exchange two of its colours, and remove a decimal point and a line one pixel thick. The check finds each of them.

It does not prove that a difference below these limits is absent: a mark of a pixel or two with little contrast can be lost. It proves nothing about who ran it. `encoding.json` is a statement until somebody repeats step 3. The encoder settings in it cannot be read back from the video; step 3 checks that they are those of this version of the tool.

The coded bytes may differ on another computer. The record names the file that was made, not a file that everybody will get.

Exit status: 0 when everything is right, 1 when the file or its record is wrong, 2 when that could not be found out,
for example because a frame or `dav1d` is missing.
