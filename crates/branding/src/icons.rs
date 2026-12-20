//! Product icons.
//!
//! Every icon is rendered from `macos/branding/tantalum.svg` ([`LOGO_SVG`]),
//! Tantalum's own placeholder art. Trivalent's logo in `build/resources/` is
//! secureblue's, and Apache-2.0 grants no right to use it for another product,
//! so the macOS app does not ship it.
//!
//! [`LOGO_SIZES`] are the spec's `### Branding ###` destinations, minus the
//! `linux/` ones. macOS takes its application icon from the `app.icns` that
//! [`write_icns`] builds. WebUI pages show [`WEBUI_DARK_LOGO`] in dark mode.
//! Upstream that file is Google's Chrome logo, so [`write_webui_dark_logo`]
//! replaces it with Tantalum's art.

use std::fs;
use std::path::Path;

use icns::{IconFamily, IconType, Image as IcnsImage, PixelFormat};
use resvg::{tiny_skia, usvg};

use crate::{Error, io_err};

/// The icon's source, relative to the repository.
pub const LOGO_SVG: &str = "macos/branding/tantalum.svg";

/// The logo `cr-toolbar` and `cr-drawer` show in dark mode, under src/.
pub const WEBUI_DARK_LOGO: &str = "ui/webui/resources/images/chrome_logo_dark.svg";

/// `(pixel size, destination under src/)`, the spec's destinations.
pub const LOGO_SIZES: &[(u32, &str)] = &[
    (16, "chrome/app/theme/chromium/product_logo_16.png"),
    (32, "chrome/app/theme/chromium/product_logo_32.png"),
    (24, "chrome/app/theme/chromium/product_logo_24.png"),
    (48, "chrome/app/theme/chromium/product_logo_48.png"),
    (64, "chrome/app/theme/chromium/product_logo_64.png"),
    (128, "chrome/app/theme/chromium/product_logo_128.png"),
    (256, "chrome/app/theme/chromium/product_logo_256.png"),
    (16, "chrome/app/theme/default_100_percent/chromium/product_logo_16.png"),
    (32, "chrome/app/theme/default_100_percent/chromium/product_logo_32.png"),
    (16, "chrome/app/theme/default_200_percent/chromium/product_logo_16.png"),
    (32, "chrome/app/theme/default_200_percent/chromium/product_logo_32.png"),
];

/// Where Chromium's macOS build takes the application icon from.
pub const MAC_ICNS: &str = "chrome/app/theme/chromium/mac/app.icns";

/// The icon types `iconutil` writes for a full `.iconset`, with pixel sizes.
const ICNS_TYPES: &[(IconType, u32)] = &[
    (IconType::RGBA32_16x16, 16),
    (IconType::RGBA32_16x16_2x, 32),
    (IconType::RGBA32_32x32, 32),
    (IconType::RGBA32_32x32_2x, 64),
    (IconType::RGBA32_128x128, 128),
    (IconType::RGBA32_128x128_2x, 256),
    (IconType::RGBA32_256x256, 256),
    (IconType::RGBA32_256x256_2x, 512),
    (IconType::RGBA32_512x512, 512),
    (IconType::RGBA32_512x512_2x, 1024),
];

/// Renders the SVG at `px` x `px` as straight (not premultiplied) RGBA.
///
/// # Errors
/// Fails if the SVG cannot be parsed or is not square.
pub fn render(svg: &Path, px: u32) -> Result<Vec<u8>, Error> {
    let img_err = |message: String| Error::Image { path: svg.to_path_buf(), message };
    let data = fs::read(svg).map_err(io_err(svg))?;
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).map_err(|e| img_err(e.to_string()))?;
    let size = tree.size();
    if (size.width() - size.height()).abs() > f32::EPSILON {
        return Err(img_err(format!("need a square image, got {}x{}", size.width(), size.height())));
    }
    let mut pixmap = tiny_skia::Pixmap::new(px, px).ok_or_else(|| img_err(format!("cannot make a {px} px canvas")))?;
    #[allow(clippy::cast_precision_loss)] // icon sizes are far below f32's exact-integer range
    let scale = px as f32 / size.width();
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Ok(pixmap
        .pixels()
        .iter()
        .flat_map(|p| {
            let c = p.demultiply();
            [c.red(), c.green(), c.blue(), c.alpha()]
        })
        .collect())
}

/// Renders the product logos into the source tree.
///
/// # Errors
/// Fails if the SVG cannot be rendered or a logo cannot be written.
pub fn write_logos(svg: &Path, src_root: &Path) -> Result<(), Error> {
    for &(px, to) in LOGO_SIZES {
        let to = src_root.join(to);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let rgba = render(svg, px)?;
        let img = image::RgbaImage::from_raw(px, px, rgba)
            .ok_or_else(|| Error::Image { path: svg.to_path_buf(), message: "wrong pixel count".into() })?;
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| Error::Image { path: to.clone(), message: e.to_string() })?;
        crate::write_if_changed(&to, &png)?;
    }
    Ok(())
}

/// Replaces the WebUI dark-mode logo with the SVG, so it stays sharp at any
/// size. The file must already exist: if upstream moves it, the build stops
/// rather than leave Chrome's logo in place unnoticed.
///
/// # Errors
/// Fails if the SVG does not parse or is not square, if the destination is
/// missing, or if it cannot be written.
pub fn write_webui_dark_logo(svg: &Path, src_root: &Path) -> Result<(), Error> {
    render(svg, 16)?;
    let to = src_root.join(WEBUI_DARK_LOGO);
    if !to.is_file() {
        return Err(Error::Image {
            path: to,
            message: "upstream no longer has this file; find where WebUI's dark-mode logo moved".into(),
        });
    }
    let bytes = fs::read(svg).map_err(io_err(svg))?;
    crate::write_if_changed(&to, &bytes)?;
    Ok(())
}

/// Builds an `.icns` with every standard size, each rendered from the SVG
/// at that size (sharper than scaling one bitmap down).
///
/// # Errors
/// Fails if the SVG cannot be rendered or the output cannot be written.
pub fn write_icns(svg: &Path, out: &Path) -> Result<(), Error> {
    let img_err = |message: String| Error::Image { path: svg.to_path_buf(), message };
    let mut family = IconFamily::new();
    for &(icon_type, px) in ICNS_TYPES {
        let icon =
            IcnsImage::from_data(PixelFormat::RGBA, px, px, render(svg, px)?).map_err(|e| img_err(e.to_string()))?;
        family.add_icon_with_type(&icon, icon_type).map_err(|e| img_err(e.to_string()))?;
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let mut bytes = Vec::new();
    family.write(&mut bytes).map_err(io_err(out))?;
    crate::write_if_changed(out, &bytes)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    fn svg() -> PathBuf {
        repo().join(LOGO_SVG)
    }

    /// Same destinations as the spec's logo copies, minus Linux's, and each
    /// at the size its file name says.
    #[test]
    fn logos_go_where_the_spec_puts_them_at_their_named_size() {
        let spec = fs::read_to_string(repo().join("build/trivalent.spec")).unwrap();
        let mut from_spec = Vec::new();
        for line in spec.lines().filter(|l| l.starts_with("cp -a %{SOURCE1") && l.contains("chrome/app/theme")) {
            let dest = line.rsplit(' ').next().unwrap_or("");
            if !dest.contains("/linux/") {
                from_spec.push(dest.to_owned());
            }
        }
        let ours: Vec<String> = LOGO_SIZES.iter().map(|(_, to)| (*to).to_owned()).collect();
        assert_eq!(ours, from_spec);
        for (px, to) in LOGO_SIZES {
            assert!(to.ends_with(&format!("_{px}.png")), "{to} at {px}");
        }
    }

    /// The art is drawn, not blank or transparent, at the smallest size too.
    #[test]
    fn the_icon_renders_with_visible_art_at_every_size() {
        for px in [16, 32, 256, 1024] {
            let rgba = render(&svg(), px).unwrap();
            assert_eq!(rgba.len(), (px * px * 4) as usize);
            let opaque = rgba.chunks(4).filter(|p| p[3] == 255).count();
            assert!(opaque * 2 > (px * px) as usize / 2, "{px} px: mostly transparent");
            let bright = rgba.chunks(4).filter(|p| p[3] == 255 && p[0] > 180 && p[1] > 180 && p[2] > 180).count();
            assert!(bright > 0, "{px} px: the letters are missing");
        }
    }

    /// The macOS build ships its own art, never Trivalent's logo.
    #[test]
    fn no_trivalent_logo_is_used() {
        let ours = render(&svg(), 256).unwrap();
        let theirs = image::open(repo().join("build/resources/trivalent256.png")).unwrap().to_rgba8().into_raw();
        assert_ne!(ours, theirs);
        assert!(!LOGO_SVG.contains("trivalent"));
    }

    #[test]
    fn icns_holds_every_size_and_decodes_back() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("app.icns");
        write_icns(&svg(), &out).unwrap();
        let family = IconFamily::read(fs::File::open(&out).unwrap()).unwrap();
        let mut types = family.available_icons();
        types.sort_by_key(|t| format!("{t:?}"));
        assert_eq!(types.len(), ICNS_TYPES.len());
        let big = family.get_icon_with_type(IconType::RGBA32_512x512_2x).unwrap();
        assert_eq!((big.width(), big.height()), (1024, 1024));
    }

    /// See `write_if_changed`: a second `brand` must not touch them.
    #[test]
    fn a_second_run_leaves_logos_and_icns_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let (src, icns) = (dir.path().join("src"), dir.path().join("app.icns"));
        let run = || {
            write_logos(&svg(), &src).unwrap();
            write_icns(&svg(), &icns).unwrap();
        };
        run();
        let mut outputs: Vec<PathBuf> = LOGO_SIZES.iter().map(|(_, to)| src.join(to)).collect();
        outputs.push(icns.clone());
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        for p in &outputs {
            fs::File::options().write(true).open(p).unwrap().set_modified(old).unwrap();
        }
        run();
        for p in &outputs {
            assert_eq!(fs::metadata(p).unwrap().modified().unwrap(), old, "{} was rewritten", p.display());
        }
    }

    /// Dark-mode Settings showed Chrome's logo until this replaced it.
    #[test]
    fn the_webui_dark_logo_becomes_tantalums() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join(WEBUI_DARK_LOGO);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(&to, "<svg><!-- Chrome --></svg>").unwrap();
        write_webui_dark_logo(&svg(), dir.path()).unwrap();
        assert_eq!(fs::read(&to).unwrap(), fs::read(svg()).unwrap());
    }

    #[test]
    fn a_missing_webui_dark_logo_stops_the_build() {
        let dir = tempfile::tempdir().unwrap();
        let err = write_webui_dark_logo(&svg(), dir.path()).unwrap_err().to_string();
        assert!(err.contains("no longer has this file"), "{err}");
        assert!(!dir.path().join(WEBUI_DARK_LOGO).exists());
    }

    #[test]
    fn a_non_square_image_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let wide = dir.path().join("wide.svg");
        fs::write(&wide, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10" width="20" height="10"/>"#)
            .unwrap();
        assert!(render(&wide, 16).unwrap_err().to_string().contains("square"));
    }
}
