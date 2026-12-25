//! Conversion of embedded colour profiles to sRGB.
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};

/// Converts pixels of 3 or 4 channels in place. Profiles which can't be used are ignored.
pub fn to_srgb(pixels: &mut [u8], channels: usize, icc_profile: &[u8]) {
    let Some(profile) = parse(icc_profile, DataColorSpace::Rgb) else {
        return;
    };
    let layout = if channels == 4 { Layout::Rgba } else { Layout::Rgb };
    let srgb = ColorProfile::new_srgb();
    let Ok(transform) = profile.create_transform_8bit(layout, &srgb, layout, TransformOptions::default()) else {
        return;
    };

    // Most profiles are sRGB. Skip them: it is faster, and avoids small rounding errors.
    let samples: Vec<u8> = (0..=255u8)
        .step_by(15)
        .flat_map(|v| sample_colors(v, channels))
        .collect();
    let mut converted = vec![0; samples.len()];
    if transform.transform(&samples, &mut converted).is_err()
        || samples.iter().zip(&converted).all(|(a, b)| a.abs_diff(*b) <= 2)
    {
        return;
    }

    let mut source = vec![0; 1024 * channels];
    for chunk in pixels.chunks_mut(1024 * channels) {
        let source = &mut source[..chunk.len()];
        source.copy_from_slice(chunk);
        if transform.transform(source, chunk).is_err() {
            return;
        }
    }
}

fn sample_colors(v: u8, channels: usize) -> impl Iterator<Item = u8> {
    let colors = [
        [v, v, v, 255],
        [v, 0, 0, 255],
        [0, v, 0, 255],
        [0, 0, v, 255],
        [255, v, 90, 255],
    ];
    colors.into_iter().flat_map(move |c| c.into_iter().take(channels))
}

/// Takes the values as stored by Adobe: 255 is no ink.
pub fn inverted_cmyk_to_rgb(cmyk: Vec<u8>, icc_profile: &[u8]) -> Vec<u8> {
    let mut rgb = vec![0; cmyk.len() / 4 * 3];
    if let Some(profile) = parse(icc_profile, DataColorSpace::Cmyk)
        && let Ok(transform) = profile.create_transform_8bit(
            // four channels, moxcms has no layout named after CMYK
            Layout::Rgba,
            &ColorProfile::new_srgb(),
            Layout::Rgb,
            TransformOptions::default(),
        )
    {
        let ink: Vec<u8> = cmyk.iter().map(|v| !v).collect();
        if transform.transform(&ink, &mut rgb).is_ok() {
            return rgb;
        }
    }
    for (rgb, [c, m, y, k]) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(cmyk.as_chunks::<4>().0) {
        *rgb = [c, m, y].map(|v| (u16::from(*v) * u16::from(*k) / 255) as u8);
    }
    rgb
}

fn parse(icc_profile: &[u8], color_space: DataColorSpace) -> Option<ColorProfile> {
    if icc_profile.is_empty() {
        return None;
    }
    ColorProfile::new_from_slice(icc_profile)
        .ok()
        .filter(|p| p.color_space == color_space)
}
