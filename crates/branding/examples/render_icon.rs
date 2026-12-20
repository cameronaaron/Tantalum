//! Writes the icon at one size as a PNG, to look at: `cargo run -p
//! tantalum-branding --example render_icon -- <out.png> <px>`.
#![forbid(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let out = args.next().ok_or("usage: render_icon <out.png> <px>")?;
    let px: u32 = args.next().ok_or("usage: render_icon <out.png> <px>")?.parse()?;
    let svg = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(tantalum_branding::icons::LOGO_SVG);
    let rgba = tantalum_branding::icons::render(&svg, px)?;
    image::RgbaImage::from_raw(px, px, rgba).ok_or("size")?.save(out)?;
    Ok(())
}
