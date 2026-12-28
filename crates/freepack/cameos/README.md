# Sidebar artwork

We generated these original scenes with OpenAI image generation from text descriptions of the free pack's designs. We selected and framed each image at sidebar size, then checked it against the battlefield models. The pack builds offline from the twelve PPM files.

![The 108 finished sidebar pictures at game resolution](preview.png)

The preview shows the Meridian Compact, Kiln Combine and Verdant Choir in groups of three rows. Each group also includes one civilian portrait. The pack adds the names, bevel and shared palette at build time.

## Editing a picture

Find its ID in [the sheet index](../src/cameo/sheets.rs). Each row of three IDs matches one row of images from left to right. Each file is a 180 × 120 binary PPM with the exact header `P6\n180 120\n255\n` and 8-bit RGB channels, with no comments or extra metadata.

Keep the 60 × 40 cells flush, without gutters, borders or lettering. For a two-line caption, keep the important details in the top 31 rows. Check both the finished icons and their match to the field units with

```sh
cargo run --release -p glasnost-freepack --example sheets -- target/cameos icons
cargo run --release -p glasnost-freepack --example sheets -- target/cameos roster
cargo test -p glasnost-freepack --lib every_referenced_cameo_has_its_own_art
```
