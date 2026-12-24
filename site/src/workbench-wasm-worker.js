/* Metrology Maven Live Workbench — Same-Origin WASI Web Worker (D-069).
 * Served strictly under /guide/workbench-wasm-worker.js so site/worker.js applies
 * `script-src 'self' 'wasm-unsafe-eval'` with zero third-party origins and zero blob: URLs.
 * Executes deterministic D0 Rust WASM kernel calls off the main UI thread so 60–120 FPS
 * WebGPU / Canvas2D viewport interaction stays responsive.
 */
(function (scope) {
  "use strict";

  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8");

  const WASI_IMPORT_NAMES = [
    "args_sizes_get", "args_get", "environ_sizes_get", "environ_get",
    "clock_time_get", "random_get", "fd_read", "fd_write", "fd_close",
    "fd_seek", "fd_fdstat_get", "fd_filestat_get", "fd_prestat_get",
    "fd_prestat_dir_name", "path_open", "proc_exit",
  ];
  const WASM_POOL_TARGET = 4;

  let wasmModule = null;
  const pool = { ready: [], inflight: 0, lastError: null };

  async function spawnInstance(mod) {
    let active = null;
    const proxy = {};
    for (const fn of WASI_IMPORT_NAMES) {
      proxy[fn] = (...args) => (active ? active[fn](...args) : 52);
    }
    const instance = await WebAssembly.instantiate(mod, { wasi_snapshot_preview1: proxy });
    return { instance, setActive: (w) => { active = w; } };
  }

  function topUpPool(mod, target) {
    const goal = target || WASM_POOL_TARGET;
    const pending = [];
    while (pool.ready.length + pool.inflight < goal) {
      pool.inflight += 1;
      const p = spawnInstance(mod)
        .then((entry) => {
          pool.lastError = null;
          pool.ready.push(entry);
        })
        .catch((err) => {
          pool.lastError = err;
        })
        .finally(() => { pool.inflight -= 1; });
      pending.push(p);
    }
    return Promise.all(pending).then(() => {
      if (pool.ready.length === 0 && pool.lastError) throw pool.lastError;
      return pool.ready.length;
    });
  }

  async function runKernelInWorker(mod, requestObj) {
    const t0 = typeof performance !== "undefined" ? performance.now() : Date.now();
    const stdinBytes = encoder.encode(JSON.stringify(requestObj));
    let stdinOffset = 0;
    const stdoutChunks = [];
    let exitCode = 0;
    let memRef = null;

    class ProcExit extends Error {
      constructor(code) {
        super("proc_exit:" + code);
        this.code = code;
      }
    }

    const view = () => new DataView(memRef.buffer);
    const u8 = () => new Uint8Array(memRef.buffer);

    const wasi = {
      args_sizes_get(argcPtr, argvBufSizePtr) {
        const dv = view();
        dv.setUint32(argcPtr, 0, true);
        dv.setUint32(argvBufSizePtr, 0, true);
        return 0;
      },
      args_get() { return 0; },
      environ_sizes_get(countPtr, bufSizePtr) {
        const dv = view();
        dv.setUint32(countPtr, 0, true);
        dv.setUint32(bufSizePtr, 0, true);
        return 0;
      },
      environ_get() { return 0; },
      clock_time_get(_id, _prec, timePtr) {
        view().setBigUint64(timePtr, 0n, true);
        return 0;
      },
      random_get(bufPtr, bufLen) {
        u8().fill(0, bufPtr, bufPtr + bufLen);
        return 0;
      },
      fd_read(fd, iovsPtr, iovsLen, nreadPtr) {
        if (fd !== 0) return 8;
        const dv = view();
        const bytes = u8();
        let total = 0;
        for (let i = 0; i < iovsLen; i++) {
          const bufPtr = dv.getUint32(iovsPtr + i * 8, true);
          const bufLen = dv.getUint32(iovsPtr + i * 8 + 4, true);
          const avail = stdinBytes.length - stdinOffset;
          if (avail <= 0) break;
          const take = Math.min(bufLen, avail);
          bytes.set(stdinBytes.subarray(stdinOffset, stdinOffset + take), bufPtr);
          stdinOffset += take;
          total += take;
        }
        dv.setUint32(nreadPtr, total, true);
        return 0;
      },
      fd_write(fd, iovsPtr, iovsLen, nwrittenPtr) {
        if (fd !== 1 && fd !== 2) return 8;
        const dv = view();
        const bytes = u8();
        let total = 0;
        for (let i = 0; i < iovsLen; i++) {
          const bufPtr = dv.getUint32(iovsPtr + i * 8, true);
          const bufLen = dv.getUint32(iovsPtr + i * 8 + 4, true);
          if (fd === 1 && bufLen > 0) stdoutChunks.push(bytes.slice(bufPtr, bufPtr + bufLen));
          total += bufLen;
        }
        dv.setUint32(nwrittenPtr, total, true);
        return 0;
      },
      fd_close() { return 8; },
      fd_seek() { return 8; },
      fd_fdstat_get() { return 8; },
      fd_filestat_get() { return 8; },
      fd_prestat_get() { return 8; },
      fd_prestat_dir_name() { return 8; },
      path_open() { return 52; },
      proc_exit(code) {
        exitCode = code;
        throw new ProcExit(code);
      },
    };

    let entry = pool.ready.length > 0 ? pool.ready.pop() : null;
    if (!entry) {
      try {
        entry = await spawnInstance(mod);
      } catch (err) {
        const ms = (typeof performance !== "undefined" ? performance.now() : Date.now()) - t0;
        return {
          exitCode: 3,
          raw: "",
          ms,
          response: { ok: false, code: "wasm_instantiate", message: String(err && err.message ? err.message : err) },
        };
      }
    }
    topUpPool(mod, WASM_POOL_TARGET).catch(() => {});

    entry.setActive(wasi);
    memRef = entry.instance.exports.memory;
    try {
      entry.instance.exports._start();
    } catch (err) {
      if (!(err instanceof ProcExit)) {
        const ms = (typeof performance !== "undefined" ? performance.now() : Date.now()) - t0;
        return {
          exitCode: 3,
          raw: "",
          ms,
          response: { ok: false, code: "wasm_trap", message: String(err && err.message ? err.message : err) },
        };
      }
    } finally {
      entry.setActive(null);
    }

    const totalLen = stdoutChunks.reduce((acc, c) => acc + c.length, 0);
    const merged = new Uint8Array(totalLen);
    let pos = 0;
    for (const c of stdoutChunks) {
      merged.set(c, pos);
      pos += c.length;
    }
    const text = decoder.decode(merged);
    const ms = (typeof performance !== "undefined" ? performance.now() : Date.now()) - t0;
    if (!text.trim()) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        ms,
        response: { ok: false, code: "wasm_empty_output", message: "WASM worker exited with empty stdout" },
      };
    }
    try {
      return { exitCode, raw: text, ms, response: JSON.parse(text) };
    } catch (err) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        ms,
        response: { ok: false, code: "wasm_invalid_json", message: String(err && err.message ? err.message : err) },
      };
    }
  }

  if (typeof scope.onmessage !== "undefined" && typeof scope.postMessage === "function") {
    scope.onmessage = async (ev) => {
      const msg = ev && ev.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "init") {
        try {
          if (msg.wasmModule instanceof WebAssembly.Module) {
            wasmModule = msg.wasmModule;
          } else if (msg.wasmBytes instanceof ArrayBuffer) {
            wasmModule = await WebAssembly.compile(msg.wasmBytes);
          } else {
            throw new Error("worker init missing wasmModule");
          }
          const readyCount = await topUpPool(wasmModule, WASM_POOL_TARGET);
          scope.postMessage({ type: "ready", pool: readyCount });
        } catch (err) {
          scope.postMessage({
            type: "init_error",
            message: String(err && err.message ? err.message : err),
          });
        }
        return;
      }
      if (msg.type === "call") {
        if (!wasmModule) {
          scope.postMessage({
            type: "result",
            id: msg.id,
            exitCode: 3,
            raw: "",
            ms: 0,
            response: { ok: false, code: "worker_not_ready", message: "WASM worker not initialized" },
          });
          return;
        }
        const out = await runKernelInWorker(wasmModule, msg.req);
        scope.postMessage({
          type: "result",
          id: msg.id,
          exitCode: out.exitCode,
          raw: out.raw,
          ms: out.ms,
          response: out.response,
        });
      }
    };
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = { runKernelInWorker, topUpPool };
  }
})(typeof self !== "undefined" ? self : globalThis);
