//! Decode a captured Android Auto video stream in software and report the
//! speed, to judge whether a CPU can keep up before a display is involved.
//!
//! ```text
//! h264-decode-bench FILE.h264 [THREADS] [PPM_OUT FRAME_INDEX]
//! ```
//!
//! The file is cut into the units the phone sent (codec configuration, then
//! one access unit each) and every unit is decoded as fast as possible. With
//! the last two arguments the picture with that index is also written as a
//! binary PPM (converted with the BT.601 limited-range matrix), which shows on
//! any machine that the decode on this one is correct.

use std::process::ExitCode;
use std::time::Instant;

use aa_video::Yuv420Frame;
use aa_video_ffmpeg::{library_version_text, split_access_units, H264Decoder};

/// One sample to an 8-bit value.
fn clamp(v: i32) -> u8 {
    u8::try_from(v.clamp(0, 255)).unwrap_or(0)
}

/// Convert a picture to packed RGB (BT.601, limited range, integer math).
fn to_rgb(frame: &Yuv420Frame<'_>) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(frame.width * frame.height * 3);
    for row in 0..frame.height {
        for col in 0..frame.width {
            let y = i32::from(frame.y[row * frame.y_stride + col]) - 16;
            let u = i32::from(frame.u[(row / 2) * frame.c_stride + col / 2]) - 128;
            let v = i32::from(frame.v[(row / 2) * frame.c_stride + col / 2]) - 128;
            rgb.push(clamp((298 * y + 409 * v + 128) >> 8));
            rgb.push(clamp((298 * y - 100 * u - 208 * v + 128) >> 8));
            rgb.push(clamp((298 * y + 516 * u + 128) >> 8));
        }
    }
    rgb
}

fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let path = args
        .get(1)
        .ok_or("usage: h264-decode-bench FILE.h264 [THREADS] [PPM_OUT FRAME_INDEX]")?;
    let threads: u32 = args.get(2).map_or(Ok(1), |s| s.parse())?;
    let ppm = match (args.get(3), args.get(4)) {
        (Some(out), Some(index)) => Some((out.clone(), index.parse::<u64>()?)),
        _ => None,
    };
    let stream = std::fs::read(path)?;
    let units = split_access_units(&stream);
    println!(
        "{}: {} bytes, {} unit(s); {}; {threads} thread(s)",
        path,
        stream.len(),
        units.len(),
        library_version_text()
    );

    let mut decoder = H264Decoder::new(threads)?;
    let mut frames = 0u64;
    let mut errors = 0u64;
    let mut slowest_us = 0u128;
    let mut size = (0, 0);
    let mut saved: Option<Vec<u8>> = None;
    let started = Instant::now();
    for unit in &units {
        let unit_started = Instant::now();
        let result = decoder.decode(unit, &mut |frame| {
            size = (frame.width, frame.height);
            if ppm.as_ref().is_some_and(|(_, index)| *index == frames) {
                saved = Some(to_rgb(frame));
            }
            frames += 1;
        });
        if let Err(e) = result {
            errors += 1;
            eprintln!("unit of {} bytes: {e}", unit.len());
        }
        slowest_us = slowest_us.max(unit_started.elapsed().as_micros());
    }
    let elapsed = started.elapsed();
    let micros = elapsed.as_micros().max(1);
    println!(
        "{frames} picture(s) of {}x{} in {} ms: {} per second, mean {} us, slowest unit {} us, {errors} error(s)",
        size.0,
        size.1,
        elapsed.as_millis(),
        u128::from(frames) * 1_000_000 / micros,
        micros / u128::from(frames.max(1)),
        slowest_us
    );
    if let (Some((out, index)), Some(rgb)) = (&ppm, &saved) {
        let mut file = format!("P6\n{} {}\n255\n", size.0, size.1).into_bytes();
        file.extend_from_slice(rgb);
        std::fs::write(out, file)?;
        println!("picture {index} written to {out}");
    }
    if errors > 0 || frames == 0 {
        return Err(format!("{errors} error(s), {frames} picture(s)").into());
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("h264-decode-bench: {e}");
            ExitCode::FAILURE
        }
    }
}
