//! RNNoise noise suppression for the microphone, as a standalone wasm module
//! loaded inside an AudioWorklet (replaces the vendored emscripten RNNoise
//! build and @sapphi-red/web-noise-suppressor).
//!
//! The denoiser itself is `nnnoiseless`, a pure-Rust port of Xiph's RNNoise.
//! It works on 480-sample (10 ms @ 48 kHz) mono frames in 16-bit PCM range;
//! the exports below take/return Web Audio floats in [-1, 1].
//!
//! ABI (all functions are `extern "C"`):
//! `rn_new() -> ctx`, `rn_input(ctx) -> *f32`, `rn_output(ctx) -> *f32`,
//! `rn_process(ctx) -> vad`, `rn_free(ctx)`, `rn_frame_size() -> u32`.

use nnnoiseless::DenoiseState;

pub const FRAME: usize = nnnoiseless::FRAME_SIZE;
const SCALE: f32 = 32768.0;

pub struct Ctx {
    state: Box<DenoiseState<'static>>,
    input: [f32; FRAME],
    output: [f32; FRAME],
}

#[no_mangle]
pub extern "C" fn rn_frame_size() -> u32 {
    FRAME as u32
}

#[no_mangle]
pub extern "C" fn rn_new() -> *mut Ctx {
    Box::into_raw(Box::new(Ctx { state: DenoiseState::new(), input: [0.0; FRAME], output: [0.0; FRAME] }))
}

/// # Safety
/// `ctx` must come from `rn_new` and not be freed.
#[no_mangle]
pub unsafe extern "C" fn rn_input(ctx: *mut Ctx) -> *mut f32 {
    (*ctx).input.as_mut_ptr()
}

/// # Safety
/// `ctx` must come from `rn_new` and not be freed.
#[no_mangle]
pub unsafe extern "C" fn rn_output(ctx: *mut Ctx) -> *mut f32 {
    (*ctx).output.as_mut_ptr()
}

/// Denoises the frame in the input buffer into the output buffer and
/// returns the voice-activity probability.
///
/// # Safety
/// `ctx` must come from `rn_new` and not be freed.
#[no_mangle]
pub unsafe extern "C" fn rn_process(ctx: *mut Ctx) -> f32 {
    let c = &mut *ctx;
    for x in c.input.iter_mut() {
        *x = (*x).clamp(-1.0, 1.0) * SCALE;
    }
    let vad = c.state.process_frame(&mut c.output, &c.input);
    for x in c.output.iter_mut() {
        *x = (*x / SCALE).clamp(-1.0, 1.0);
    }
    vad
}

/// # Safety
/// `ctx` must come from `rn_new`; it must not be used afterwards.
#[no_mangle]
pub unsafe extern "C" fn rn_free(ctx: *mut Ctx) {
    if !ctx.is_null() {
        drop(Box::from_raw(ctx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech-like tone + noise goes in; finite, bounded audio comes out and
    /// the noise floor of a pure-noise input is reduced.
    #[test]
    fn denoises_frames() {
        unsafe {
            let ctx = rn_new();
            let mut seed = 12345u32;
            let mut noise = || {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                ((seed >> 16) as f32 / 32768.0 - 1.0) * 0.05
            };
            let (mut in_energy, mut out_energy) = (0.0f32, 0.0f32);
            for f in 0..50 {
                let input = std::slice::from_raw_parts_mut(rn_input(ctx), FRAME);
                for x in input.iter_mut() {
                    *x = noise();
                }
                if f >= 10 {
                    in_energy += input.iter().map(|x| x * x).sum::<f32>();
                }
                rn_process(ctx);
                let out = std::slice::from_raw_parts(rn_output(ctx), FRAME);
                assert!(out.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
                if f >= 10 {
                    out_energy += out.iter().map(|x| x * x).sum::<f32>();
                }
            }
            rn_free(ctx);
            assert!(out_energy < in_energy * 0.5, "noise not reduced: {out_energy} vs {in_energy}");
        }
    }
}
