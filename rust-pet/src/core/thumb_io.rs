use std::path::Path;

pub struct DecodedImage {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

const MAX_PNG_SIDE: u32 = 4096;
const MAX_PNG_BYTES: usize = 64 * 1024 * 1024;

pub fn decode_png_rgba(path: &Path) -> Option<DecodedImage> {
    let file = std::fs::File::open(path).ok()?;
    let mut dec = png::Decoder::new(file);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let hdr = reader.info();
    let out_len = reader.output_buffer_size();
    if hdr.width == 0
        || hdr.height == 0
        || hdr.width > MAX_PNG_SIDE
        || hdr.height > MAX_PNG_SIDE
        || out_len > MAX_PNG_BYTES
    {
        return None;
    }
    let mut buf = vec![0u8; out_len];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    if w == 0 || h == 0 || w > MAX_PNG_SIDE as usize || h > MAX_PNG_SIDE as usize {
        return None;
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    match info.color_type {
        png::ColorType::Rgba => {
            rgba.extend_from_slice(&buf[..w * h * 4]);
        }
        png::ColorType::Rgb => {
            for px in buf[..w * h * 3].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
        }
        _ => return None,
    }
    Some(DecodedImage { w, h, rgba })
}

pub fn write_unpremul_rgba_png(path: &Path, w: u32, h: u32, premul: &[u8]) -> bool {
    let Some(parent) = path.parent() else { return false };
    let _ = std::fs::create_dir_all(parent);
    let mut straight = vec![0u8; premul.len()];
    for (src, dst) in premul.as_chunks::<4>().0.iter().zip(straight.as_chunks_mut::<4>().0.iter_mut()) {
        let a = src[3];
        if a == 0 {
            continue;
        }
        if a == 255 {
            dst.copy_from_slice(src);
        } else {
            let au = a as u32;
            dst[0] = ((src[0] as u32 * 255 + au / 2) / au).min(255) as u8;
            dst[1] = ((src[1] as u32 * 255 + au / 2) / au).min(255) as u8;
            dst[2] = ((src[2] as u32 * 255 + au / 2) / au).min(255) as u8;
            dst[3] = a;
        }
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let Ok(file) = std::fs::File::create(&tmp) else { return false };
    let w_buf = std::io::BufWriter::new(file);
    let mut enc = png::Encoder::new(w_buf, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let ok = enc
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&straight))
        .is_ok();
    if ok {
        std::fs::rename(&tmp, path).is_ok()
    } else {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}
