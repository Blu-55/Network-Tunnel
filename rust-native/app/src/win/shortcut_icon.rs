//! A desktop shortcut keeps the app's icon, with our green tile in its
//! bottom-right corner (opposite the Windows shortcut arrow).

use super::icon;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

pub(super) fn cached(app_path: &str) -> io::Result<PathBuf> {
    let hash = Sha256::digest(app_path.as_bytes());
    let directory = crate::settings::settings_dir().join("shortcut-icons");
    let destination = directory.join(format!("{hash:x}.ico"));
    if !destination.is_file() {
        fs::create_dir_all(&directory)?;
        let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
        temporary.write_all(&render(app_path))?;
        if let Err(error) = temporary.persist_noclobber(&destination) {
            if error.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.error);
            }
        }
    }
    Ok(destination)
}

fn render(app_path: &str) -> Vec<u8> {
    const SIZES: [u8; 5] = [16, 24, 32, 48, 64];
    let mut bytes = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut images = Vec::new();
    for size in SIZES {
        let n = usize::from(size);
        let mut pixels = icon::path_icon_rgba(app_path, u32::from(size))
            .unwrap_or_else(|| icon::logo_rgba(u32::from(size), false));
        let badge_size = (n / 2).max(8);
        let logo = icon::logo_rgba(badge_size as u32, true);
        let start = n - badge_size - 1;
        let badge_center = start as f32 + badge_size as f32 / 2.0;
        let radius = badge_size as f32 / 2.0 + 1.0;
        for y in start.saturating_sub(1)..n {
            for x in start.saturating_sub(1)..n {
                let dx = x as f32 + 0.5 - badge_center;
                let dy = y as f32 + 0.5 - badge_center;
                if dx * dx + dy * dy <= radius * radius {
                    let offset = (y * n + x) * 4;
                    pixels[offset..offset + 4].copy_from_slice(&[5, 24, 15, 255]);
                }
            }
        }
        for y in 0..badge_size {
            for x in 0..badge_size {
                let source = (y * badge_size + x) * 4;
                let dest = ((start + y) * n + start + x) * 4;
                let alpha = u16::from(logo[source + 3]);
                if alpha != 0 {
                    for channel in 0..3 {
                        pixels[dest + channel] = ((u16::from(logo[source + channel]) * alpha
                            + u16::from(pixels[dest + channel]) * (255 - alpha))
                            / 255) as u8;
                    }
                    pixels[dest + 3] = 255;
                }
            }
        }

        let image = icon_bitmap(n, &pixels);
        bytes.extend([size, size, 0, 0, 1, 0, 32, 0]);
        bytes.extend((image.len() as u32).to_le_bytes());
        let offset = 6 + SIZES.len() * 16 + images.len();
        bytes.extend((offset as u32).to_le_bytes());
        images.extend(image);
    }
    bytes.extend(images);
    bytes
}

fn icon_bitmap(size: usize, rgba: &[u8]) -> Vec<u8> {
    // ICO's DIB height includes the bottom-up BGRA image and 1-bit AND mask.
    let mut bytes = Vec::new();
    bytes.extend(40u32.to_le_bytes());
    bytes.extend((size as u32).to_le_bytes());
    bytes.extend((size as u32 * 2).to_le_bytes());
    bytes.extend([1, 0, 32, 0]);
    bytes.resize(40, 0);
    let mask_stride = size.div_ceil(32) * 4;
    let mut mask = vec![0; mask_stride * size];
    for (row, rgba_row) in rgba.rchunks_exact(size * 4).enumerate() {
        for (col, &[r, g, b, a]) in rgba_row.as_chunks::<4>().0.iter().enumerate() {
            bytes.extend([b, g, r, a]);
            if a == 0 {
                mask[row * mask_stride + col / 8] |= 0x80 >> (col % 8);
            }
        }
    }
    bytes.extend(mask);
    bytes
}
