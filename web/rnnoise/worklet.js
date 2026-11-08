// AudioWorklet registration glue for the Rust RNNoise denoiser
// (crates/rnnoise → rnnoise/teamsync_rnnoise.wasm). Browsers only accept a
// JS module for registerProcessor(); all signal processing happens in Rust.
// Render quanta (128 samples) are buffered into 480-sample frames.
class TeamSyncRnnoise extends AudioWorkletProcessor {
  constructor(options) {
    super();
    const bytes = options.processorOptions.wasmBinary;
    const { exports } = new WebAssembly.Instance(new WebAssembly.Module(bytes), {});
    this.x = exports;
    this.ctx = exports.rn_new();
    this.frame = exports.rn_frame_size();
    this.inBuf = new Float32Array(this.frame);
    this.inLen = 0;
    this.out = new Float32Array(this.frame * 3);
    this.outLen = 0;
    this.alive = true;
    this.port.onmessage = (e) => {
      if (e.data === 'destroy' && this.alive) {
        this.alive = false;
        exports.rn_free(this.ctx);
      }
    };
  }

  process(inputs, outputs) {
    if (!this.alive) return false;
    const input = inputs[0] && inputs[0][0];
    const output = outputs[0][0];
    const n = output.length;
    for (let i = 0; i < n; i++) {
      this.inBuf[this.inLen++] = input ? input[i] : 0;
      if (this.inLen === this.frame) {
        const mem = this.x.memory.buffer;
        new Float32Array(mem, this.x.rn_input(this.ctx), this.frame).set(this.inBuf);
        this.x.rn_process(this.ctx);
        this.out.set(new Float32Array(this.x.memory.buffer, this.x.rn_output(this.ctx), this.frame), this.outLen);
        this.outLen += this.frame;
        this.inLen = 0;
      }
    }
    if (this.outLen >= n) {
      output.set(this.out.subarray(0, n));
      this.out.copyWithin(0, n, this.outLen);
      this.outLen -= n;
    } else {
      output.fill(0);
    }
    return true;
  }
}

registerProcessor('teamsync-rnnoise', TeamSyncRnnoise);
