/* Metrology Maven Live Workbench — zero-dependency client-side Rust WASM metrology suite.
 * Runs real workspace crates (`fid-fit`, `fid-gps`, `fid-kdec`, `fid-num`, `fid-canon`,
 * `fid-pkg`, `fid-report-pdf`, `fid-scan-cmp`, `fid-align-solve`, `fid-stats`) compiled to
 * `wasm32-wasip1` completely locally in browser memory.
 * Zero third-party origins (REQ-OUTR.SITE-007); strict `style-src 'self'` (zero inline style writes).
 */
(function () {
  "use strict";

  const encoder = new TextEncoder();
  const decoder = new TextDecoder("utf-8");

  // ---------------------------------------------------------------- WASI Host & Async Pool
  // Chrome caps synchronous `new WebAssembly.Instance` on the main thread at 8 MiB, whereas
  // async `WebAssembly.instantiate` has no 8 MiB cap. A tiny WeakMap-keyed pool of pre-instantiated
  // WASI instances (with a per-call proxy) keeps `runKernelWasm` synchronous for all UI tabs and
  // zero-overhead while supporting arbitrary WASM sizes across Chrome, Safari and Firefox.
  const WASI_IMPORT_NAMES = [
    "args_sizes_get", "args_get", "environ_sizes_get", "environ_get",
    "clock_time_get", "random_get", "fd_read", "fd_write", "fd_close",
    "fd_seek", "fd_fdstat_get", "fd_filestat_get", "fd_prestat_get",
    "fd_prestat_dir_name", "path_open", "proc_exit",
  ];
  const wasmPools = new WeakMap();
  const WASM_POOL_TARGET = 3;

  async function spawnPooledInstance(wasmModule) {
    let active = null;
    const proxy = {};
    for (const fn of WASI_IMPORT_NAMES) {
      proxy[fn] = (...args) => (active ? active[fn](...args) : 52);
    }
    const instance = await WebAssembly.instantiate(wasmModule, { wasi_snapshot_preview1: proxy });
    return { instance, setActive: (w) => { active = w; } };
  }

  function topUpWasmPool(wasmModule, target) {
    let ps = wasmPools.get(wasmModule);
    if (!ps) {
      ps = { ready: [], inflight: 0, lastError: null };
      wasmPools.set(wasmModule, ps);
    }
    const goal = target || WASM_POOL_TARGET;
    const pending = [];
    while (ps.ready.length + ps.inflight < goal) {
      ps.inflight += 1;
      const p = spawnPooledInstance(wasmModule)
        .then((entry) => {
          ps.lastError = null;
          ps.ready.push(entry);
        })
        .catch((err) => {
          ps.lastError = err;
        })
        .finally(() => { ps.inflight -= 1; });
      pending.push(p);
    }
    return Promise.all(pending).then(() => {
      if (ps.ready.length === 0 && ps.lastError) {
        throw ps.lastError;
      }
      return ps.ready.length;
    });
  }

  function runKernelWasm(wasmModule, requestObj) {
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

    let instance;
    let releaseActive = null;
    const ps = wasmPools.get(wasmModule);
    const pooled = ps && ps.ready.length > 0 ? ps.ready.pop() : null;
    if (pooled) {
      pooled.setActive(wasi);
      instance = pooled.instance;
      releaseActive = () => pooled.setActive(null);
      topUpWasmPool(wasmModule, WASM_POOL_TARGET).catch(() => {});
    } else {
      if (ps) topUpWasmPool(wasmModule, WASM_POOL_TARGET).catch(() => {});
      try {
        instance = new WebAssembly.Instance(wasmModule, { wasi_snapshot_preview1: wasi });
      } catch (err) {
        const cause = ps && ps.lastError ? ps.lastError : err;
        return {
          exitCode: 3,
          raw: "",
          response: { ok: false, code: "wasm_instantiate", message: String(cause && cause.message ? cause.message : cause) },
        };
      }
    }
    memRef = instance.exports.memory;
    try {
      instance.exports._start();
    } catch (err) {
      if (!(err instanceof ProcExit)) {
        return {
          exitCode: 3,
          raw: "",
          response: { ok: false, code: "wasm_trap", message: String(err && err.message ? err.message : err) },
        };
      }
    } finally {
      if (releaseActive) releaseActive();
    }

    const totalLen = stdoutChunks.reduce((acc, c) => acc + c.length, 0);
    const merged = new Uint8Array(totalLen);
    let pos = 0;
    for (const c of stdoutChunks) {
      merged.set(c, pos);
      pos += c.length;
    }
    const text = decoder.decode(merged);
    if (!text.trim()) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        response: { ok: false, code: "wasm_empty_output", message: "WASM module exited with empty stdout" },
      };
    }
    try {
      return { exitCode, raw: text, response: JSON.parse(text) };
    } catch (err) {
      return {
        exitCode: exitCode || 3,
        raw: text,
        response: { ok: false, code: "wasm_invalid_json", message: String(err && err.message ? err.message : err) },
      };
    }
  }

  async function verifyWasmDigest(bytes, expected) {
    if (typeof expected !== "string" || !/^sha256:[0-9a-f]{64}$/.test(expected)) {
      throw new Error("no expected WASM digest on the page");
    }
    const subtle = typeof crypto !== "undefined" && crypto.subtle ? crypto.subtle : null;
    if (!subtle) throw new Error("Web Crypto unavailable, cannot check the WASM digest");
    const hash = new Uint8Array(await subtle.digest("SHA-256", bytes));
    let hex = "";
    for (const b of hash) hex += b.toString(16).padStart(2, "0");
    const got = "sha256:" + hex;
    if (got !== expected) throw new Error("WASM digest mismatch: got " + got + ", page expects " + expected);
    return got;
  }

  // ---------------------------------------------------------------- Base64 & ZIP Tamper Demo
  function bytesToBase64(bytes) {
    let bin = "";
    const step = 8192;
    for (let i = 0; i < bytes.length; i += step) {
      const sub = bytes.subarray(i, Math.min(i + step, bytes.length));
      bin += String.fromCharCode.apply(null, sub);
    }
    return typeof btoa === "function" ? btoa(bin) : Buffer.from(bytes).toString("base64");
  }

  function base64ToBytes(b64) {
    if (typeof atob === "function") {
      const bin = atob(b64);
      const out = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
      return out;
    }
    return new Uint8Array(Buffer.from(b64, "base64"));
  }

  const CRC_TABLE = (() => {
    const t = new Uint32Array(256);
    for (let n = 0; n < 256; n++) {
      let c = n;
      for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
      t[n] = c >>> 0;
    }
    return t;
  })();

  function crc32(bytes) {
    let c = 0xffffffff;
    for (let i = 0; i < bytes.length; i++) c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  }

  /**
   * Rewrites one member (`targetPath`) inside a ZIP archive with `newBodyBytes` encoded as a
   * valid RFC 1951 uncompressed DEFLATE block and recomputes the ZIP CRC-32 & central directory
   * offsets. Standard `unzip -t` passes cleanly, proving `fid-pkg` catches silent tampering via
   * SHA-256 manifest/statement verification (`pkg.digest_mismatch`).
   */
  function tamperMemberInZip(zipBytes, targetPath, newBodyBytes) {
    const dv = new DataView(zipBytes.buffer, zipBytes.byteOffset, zipBytes.byteLength);
    let eocdOff = -1;
    for (let i = zipBytes.length - 22; i >= Math.max(0, zipBytes.length - 65557); i--) {
      if (dv.getUint32(i, true) === 0x06054b50) { eocdOff = i; break; }
    }
    if (eocdOff < 0) throw new Error("ZIP EOCD not found");
    const cdCount = dv.getUint16(eocdOff + 10, true);
    const cdOff = dv.getUint32(eocdOff + 16, true);

    const entries = [];
    let p = cdOff;
    for (let i = 0; i < cdCount; i++) {
      if (dv.getUint32(p, true) !== 0x02014b50) throw new Error("Bad central directory entry");
      const nameLen = dv.getUint16(p + 28, true);
      const extraLen = dv.getUint16(p + 30, true);
      const commentLen = dv.getUint16(p + 32, true);
      const localOff = dv.getUint32(p + 42, true);
      const compSize = dv.getUint32(p + 20, true);
      const name = decoder.decode(zipBytes.subarray(p + 46, p + 46 + nameLen));
      const cdSlice = zipBytes.slice(p, p + 46 + nameLen + extraLen + commentLen);
      const lNameLen = dv.getUint16(localOff + 26, true);
      const lExtraLen = dv.getUint16(localOff + 28, true);
      const localHeader = zipBytes.slice(localOff, localOff + 30 + lNameLen + lExtraLen);
      const dataStart = localOff + 30 + lNameLen + lExtraLen;
      const data = zipBytes.slice(dataStart, dataStart + compSize);
      entries.push({ name, cdSlice, localHeader, data });
      p += 46 + nameLen + extraLen + commentLen;
    }

    let replaced = false;
    for (const ent of entries) {
      if (ent.name === targetPath) {
        const len = newBodyBytes.length;
        // Multi-block RFC 1951 stored deflate (65,535 bytes max per stored block).
        const maxBlock = 65535;
        const numBlocks = Math.max(1, Math.ceil(len / maxBlock));
        const deflate = new Uint8Array(len + numBlocks * 5);
        let srcOff = 0;
        let dstOff = 0;
        for (let b = 0; b < numBlocks; b++) {
          const chunkLen = Math.min(maxBlock, len - srcOff);
          const nlen = (~chunkLen) & 0xffff;
          deflate[dstOff] = b === numBlocks - 1 ? 0x01 : 0x00;
          deflate[dstOff + 1] = chunkLen & 0xff;
          deflate[dstOff + 2] = (chunkLen >>> 8) & 0xff;
          deflate[dstOff + 3] = nlen & 0xff;
          deflate[dstOff + 4] = (nlen >>> 8) & 0xff;
          deflate.set(newBodyBytes.subarray(srcOff, srcOff + chunkLen), dstOff + 5);
          srcOff += chunkLen;
          dstOff += 5 + chunkLen;
        }
        const crc = crc32(newBodyBytes);

        const ldv = new DataView(ent.localHeader.buffer, ent.localHeader.byteOffset, ent.localHeader.byteLength);
        ldv.setUint16(8, 8, true); // deflate
        ldv.setUint32(14, crc, true);
        ldv.setUint32(18, deflate.length, true);
        ldv.setUint32(22, len, true);

        const cdv = new DataView(ent.cdSlice.buffer, ent.cdSlice.byteOffset, ent.cdSlice.byteLength);
        cdv.setUint16(10, 8, true);
        cdv.setUint32(16, crc, true);
        cdv.setUint32(20, deflate.length, true);
        cdv.setUint32(24, len, true);

        ent.data = deflate;
        replaced = true;
      }
    }
    if (!replaced) throw new Error("Member not found in archive: " + targetPath);

    const parts = [];
    let offset = 0;
    for (const ent of entries) {
      const cdv = new DataView(ent.cdSlice.buffer, ent.cdSlice.byteOffset, ent.cdSlice.byteLength);
      cdv.setUint32(42, offset, true);
      parts.push(ent.localHeader, ent.data);
      offset += ent.localHeader.length + ent.data.length;
    }
    const newCdOff = offset;
    let newCdSize = 0;
    for (const ent of entries) {
      parts.push(ent.cdSlice);
      newCdSize += ent.cdSlice.length;
    }
    const eocd = zipBytes.slice(eocdOff, eocdOff + 22);
    const edv = new DataView(eocd.buffer, eocd.byteOffset, eocd.byteLength);
    edv.setUint32(12, newCdSize, true);
    edv.setUint32(16, newCdOff, true);
    edv.setUint16(20, 0, true); // archive comment stripped when slicing 22-byte EOCD
    parts.push(eocd);

    const total = parts.reduce((a, b) => a + b.length, 0);
    const out = new Uint8Array(total);
    let cursor = 0;
    for (const part of parts) {
      out.set(part, cursor);
      cursor += part.length;
    }
    return out;
  }

  const TAB_CATEGORIES = [
    { id: "all", label: "All Tools", tabs: null },
    { id: "inspect", label: "Inspection & FAI", tabs: ["inspect", "form", "verify", "fai"] },
    { id: "scan3d", label: "3D Scan & Mesh", tabs: ["scan", "mesh", "section", "edge", "poly", "multireg", "select", "webgpu3d"] },
    { id: "gdt", label: "GD&T & Uncertainty", tabs: ["dmt", "fcf", "pattern", "unc", "risk"] },
    { id: "geom", label: "Geometry & Alignment", tabs: ["primitives", "filter", "construct", "align", "nurbs", "cadexport"] },
    { id: "kernel", label: "Kernel, QIF & Replay", tabs: ["kernel", "qif", "replay", "units", "solv", "hal"] },
    { id: "trust", label: "Crypto & Governance", tabs: ["dsse", "chain", "profile", "uuid", "vocab"] },
    { id: "msa", label: "Shop-Floor MSA & Cal", tabs: ["msa", "bias", "thermal", "cmm10360", "stackup"] },
    { id: "calc", label: "Precision Calculators", tabs: ["thread", "surface", "taper", "nonnormal", "sampling"] },
  ];

  const TAB_CLI_SNIPPETS = {
    inspect: `echo '{"op":"workbench.inspect_part","params":{"preset":"manifold_pass"}}' | cargo run -q -p fid-guide-wasm`,
    scan: `echo '{"op":"workbench.scan_compare","params":{"preset":"stepped_block","metric":"point_to_plane"}}' | cargo run -q -p fid-guide-wasm`,
    form: `echo '{"op":"workbench.form_fit","params":{"feature":"circle2d","unit":"mm","tolerance":0.05,"points":[[10.01,0],[7.07,7.07],[0,10.01],[-7.07,7.07],[-10.01,0],[-7.07,-7.07],[0,-10.01],[7.07,-7.07]]}}' | cargo run -q -p fid-guide-wasm`,
    verify: `cargo run --release -p fid-slice -- --verify ./out/result-package.zip --json`,
    mesh: `echo '{"op":"workbench.mesh_inspect","params":{"preset":"defective_bracket"}}' | cargo run -q -p fid-guide-wasm`,
    section: `echo '{"op":"workbench.section_slice","params":{"preset":"flange_ring","mode":"parallel","axis":"z","count":4}}' | cargo run -q -p fid-guide-wasm`,
    edge: `echo '{"op":"workbench.edge_analyze","params":{"profile":"machined_burr","burr_mm":0.18,"theta_deg":30}}' | cargo run -q -p fid-guide-wasm`,
    poly: `echo '{"op":"workbench.cloud_mesh","params":{"preset":"wing_panel","smoothing":true}}' | cargo run -q -p fid-guide-wasm`,
    dmt: `echo '{"op":"workbench.dmt_compare","params":{"callout":"size_envelope"}}' | cargo run -q -p fid-guide-wasm`,
    fcf: `echo '{"op":"workbench.gdt_fcf","params":{"feature_kind":"hole","modifier":"MMC","actual_dia_mm":10.06,"dx_mm":0.055,"dy_mm":-0.042}}' | cargo run -q -p fid-guide-wasm`,
    pattern: `echo '{"op":"workbench.pattern_eval","params":{"preset":"bolt_circle_6","modifier":"MMC"}}' | cargo run -q -p fid-guide-wasm`,
    unc: `echo '{"op":"workbench.unc_budget","params":{"preset":"cmm_aluminum","temp_dist":"arcsine","seed":2026}}' | cargo run -q -p fid-guide-wasm`,
    risk: `echo '{"op":"workbench.decision_risk","params":{"guard_r":1.0}}' | cargo run -q -p fid-guide-wasm`,
    primitives: `echo '{"op":"workbench.primitive_fit","params":{"primitive":"cone","form_error_um":18.0,"noise_um":3.0}}' | cargo run -q -p fid-guide-wasm`,
    filter: `echo '{"op":"workbench.filter_points","params":{"feature":"circle2","spike_count":4,"spike_um":140.0,"k":2.5}}' | cargo run -q -p fid-guide-wasm`,
    construct: `echo '{"op":"workbench.construct_geom","params":{"kind":"plane_plane_int","angle_deg":60.0,"offset_mm":18.0}}' | cargo run -q -p fid-guide-wasm`,
    align: `echo '{"op":"workbench.align_methods","params":{"shift_mm":14.0,"rot_deg":8.5,"pad_wear_um":35.0}}' | cargo run -q -p fid-guide-wasm`,
    nurbs: `echo '{"op":"workbench.nurbs_eval","params":{"preset":"airfoil_suction","profile_tol_mm":0.12,"bump_um":42.0}}' | cargo run -q -p fid-guide-wasm`,
    kernel: `echo '{"op":"workbench.kernel_eval","params":{"algorithm":"fit.cylinder.ls@1.0.0","form_um":14.0,"seed":2026}}' | cargo run -q -p fid-guide-wasm`,
    qif: `echo '{"op":"workbench.qif_check","params":{"preset":"qif3_bearing_fai"}}' | cargo run -q -p fid-guide-wasm`,
    replay: `echo '{"op":"workbench.replay_compare","params":{"determinism":"D1","same_manifest":false,"same_platform_class":false,"delta_nm":0.4}}' | cargo run -q -p fid-guide-wasm`,
    units: `echo '{"op":"workbench.num_convert","params":{"mode":"length","value":25.00004,"decimals":3,"lower_limit":24.98,"upper_limit":25.0,"nominal_mm":25.0,"fit_code":"H7/g6"}}' | cargo run -q -p fid-guide-wasm`,
    fai: `echo '{"op":"workbench.fai_export","params":{"preset":"aerospace_manifold_16","rule":"iso_guard_band"}}' | cargo run -q -p fid-guide-wasm`,
    dsse: `echo '{"op":"workbench.dsse_verify","params":{"preset":"ed25519_valid"}}' | cargo run -q -p fid-guide-wasm`,
    chain: `echo '{"op":"workbench.chain_audit","params":{"attack":"clean"}}' | cargo run -q -p fid-guide-wasm`,
    profile: `echo '{"op":"workbench.profile_inspect","params":{"profile":"regulated","tenant_preset":"two_stage_qa"}}' | cargo run -q -p fid-guide-wasm`,
    uuid: `echo '{"op":"workbench.uuid_derive","params":{"namespace":"qif_project","part_number":"MM-AERO-401","revision":"Rev-C"}}' | cargo run -q -p fid-guide-wasm`,
    vocab: `echo '{"op":"workbench.vocab_lint","params":{"preset":"clean_fai_report"}}' | cargo run -q -p fid-guide-wasm`,
    msa: `echo '{"op":"workbench.msa_grr","params":{"preset":"capable_cmm_bore"}}' | cargo run -q -p fid-guide-wasm`,
    bias: `echo '{"op":"workbench.msa_linearity","params":{"preset":"linear_grade0_cmm"}}' | cargo run -q -p fid-guide-wasm`,
    thermal: `echo '{"op":"workbench.thermal_comp","params":{"part_material":"aluminum_6061","scale_material":"zerodur","length_mm":250,"t_part_c":24.0,"t_scale_c":22.0}}' | cargo run -q -p fid-guide-wasm`,
    cmm10360: `echo '{"op":"workbench.cmm_mpe","params":{"preset":"bridge_cmm_pass"}}' | cargo run -q -p fid-guide-wasm`,
    stackup: `echo '{"op":"workbench.tol_stackup","params":{"preset":"gearbox_shaft_endplay","seed":2026}}' | cargo run -q -p fid-guide-wasm`,
    multireg: `echo '{"op":"workbench.cloud_register","params":{"preset":"three_view_connected"}}' | cargo run -q -p fid-guide-wasm`,
    select: `echo '{"op":"workbench.cloud_select","params":{"operation":"intersection","box_half_mm":28,"normal_cone_deg":35}}' | cargo run -q -p fid-guide-wasm`,
    cadexport: `echo '{"op":"workbench.cad_export_plan","params":{"preset":"datum_frame_assembly","margin_mm":2.5}}' | cargo run -q -p fid-guide-wasm`,
    solv: `echo '{"op":"workbench.solver_bench","params":{"benchmark":"circle_ls_eccentric","method":"lm","starts":6,"seed":2026}}' | cargo run -q -p fid-guide-wasm`,
    hal: `echo '{"op":"workbench.hal_encode","params":{"scenario":"cmm_full_session","raw_counts":250018,"scale":1e-7,"unit":"m"}}' | cargo run -q -p fid-guide-wasm`,
    thread: `echo '{"op":"workbench.thread_3wire","params":{"preset":"m10x1_5_6g"}}' | cargo run -q -p fid-guide-wasm`,
    surface: `echo '{"op":"workbench.surface_roughness","params":{"preset":"honed_plateau_bore"}}' | cargo run -q -p fid-guide-wasm`,
    taper: `echo '{"op":"workbench.taper_sine","params":{"preset":"iso_7_24_cat40"}}' | cargo run -q -p fid-guide-wasm`,
    nonnormal: `echo '{"op":"workbench.cap_nonnormal","params":{"preset":"unilateral_true_pos"}}' | cargo run -q -p fid-guide-wasm`,
    sampling: `echo '{"op":"workbench.cmm_sampling","params":{"preset":"trilobe_under_sampled"}}' | cargo run -q -p fid-guide-wasm`,
    webgpu3d: `echo '{"op":"workbench.scan_compare","params":{"preset":"stepped_block","metric":"point_to_plane"}}' | cargo run -q -p fid-guide-wasm`,
  };

  const SPC_CLI_SNIPPET = `echo '{"op":"workbench.spc_analyze","params":{"unit":"mm","lsl":19.98,"usl":20.02,"rule_set":"nelson","values":[20.001,19.999,20.002,19.998,20.0,20.001,19.999,20.0,19.998,20.001,19.999,20.0,19.997,19.999,20.001,20.003,20.005,20.007,20.009,20.012]}}' | cargo run -q -p fid-guide-wasm`;

  // Shared deterministic scan-compare point limit & sampler (identical formula to workbench-webgpu.js & Rust MAX_SCAN_POINTS).
  const MAX_SCAN_COMPARE_POINTS = 5000;
  function downsampleEvenly(rows, maxCount) {
    const cap = maxCount || MAX_SCAN_COMPARE_POINTS;
    if (!Array.isArray(rows) || rows.length <= cap) return rows;
    const out = new Array(cap);
    const total = rows.length;
    for (let i = 0; i < cap; i++) out[i] = rows[Math.floor((i * total) / cap)];
    return out;
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {
      runKernelWasm,
      verifyWasmDigest,
      tamperMemberInZip,
      bytesToBase64,
      base64ToBytes,
      MAX_SCAN_COMPARE_POINTS,
      downsampleEvenly,
      TAB_CATEGORIES,
      TAB_CLI_SNIPPETS,
      SPC_CLI_SNIPPET,
    };
    return;
  }

  // ---------------------------------------------------------------- DOM & SVG Helpers
  const SVG_NS = "http://www.w3.org/2000/svg";

  function el(tag, attrs, children) {
    const node = document.createElement(tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) {
        if (v == null) continue;
        if (k === "className") node.className = v;
        else if (k === "textContent") node.textContent = v;
        else if (k === "checked") node.checked = Boolean(v);
        else if (k === "disabled") node.disabled = Boolean(v);
        else if (k === "value") node.value = String(v);
        else if (k.startsWith("on") && typeof v === "function") node.addEventListener(k.slice(2), v);
        else node.setAttribute(k, String(v));
      }
    }
    if (children) {
      for (const ch of children) {
        if (ch == null) continue;
        node.appendChild(typeof ch === "string" ? document.createTextNode(ch) : ch);
      }
    }
    return node;
  }

  function sel(tag, attrs, text) {
    const node = document.createElementNS(SVG_NS, tag);
    if (attrs) {
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
    }
    if (text != null) node.textContent = text;
    return node;
  }

  function fmt(n, digits) {
    if (typeof n !== "number" || !Number.isFinite(n)) return "\u2014";
    return n.toFixed(digits == null ? 4 : digits);
  }

  function triggerDownload(filename, bytesOrStr, mime) {
    const blob = new Blob([bytesOrStr], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1500);
  }

  function getThemeColors() {
    const cs = getComputedStyle(document.documentElement);
    const read = (k, fb) => (cs.getPropertyValue("--s-" + k) || cs.getPropertyValue("--" + k) || "").trim() || fb;
    return {
      paper: read("paper", "#f5f7fa"),
      sheet: read("sheet", "#ffffff"),
      elevated: read("elevated", "#eef2f6"),
      viewport: read("viewport", read("paper", "#0e141b")),
      ink: read("ink", "#11171d"),
      ink2: read("ink-2", "#465363"),
      rule: read("rule", "#d5dbe2"),
      accent: read("accent", "#386300"),
      onAccent: read("on-accent", "#ffffff"),
      ruby: read("ruby", "#a41935"),
      steel: read("steel", "#16568b"),
      ok: read("ok", "#096245"),
      warn: read("warn", "#7e4800"),
    };
  }

  function hexToRgb(hex) {
    let h = hex.replace("#", "").trim();
    if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
    const n = parseInt(h, 16);
    if (!Number.isFinite(n)) return [47, 95, 138];
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function lerpRgb(a, b, t) {
    const c = Math.max(0, Math.min(1, t));
    return `rgb(${Math.round(a[0] + (b[0] - a[0]) * c)},${Math.round(a[1] + (b[1] - a[1]) * c)},${Math.round(a[2] + (b[2] - a[2]) * c)})`;
  }

  function devColor(devUm, tolUm, theme) {
    const ratio = Math.max(-1.5, Math.min(1.5, devUm / Math.max(tolUm, 1e-6)));
    const blue = hexToRgb(theme.steel);
    const green = hexToRgb(theme.ok);
    const red = hexToRgb(theme.ruby);
    if (ratio < 0) return lerpRgb(green, blue, Math.min(1, -ratio));
    return lerpRgb(green, red, Math.min(1, ratio));
  }

  function parseNumericTable(text, expectedCols) {
    const rows = [];
    for (const rawLine of text.split(/\r?\n/)) {
      const line = rawLine.trim();
      if (!line || line.startsWith("#") || line.startsWith("//")) continue;
      // Preserve empty columns on comma/semicolon-delimited rows so `5,,5,10` never collapses into `[5,5,10]`.
      const parts = /[,;]/.test(line)
        ? line.split(/[,;]/).map((s) => s.trim())
        : line.split(/\s+/).filter(Boolean);
      if (parts.some((s) => s === "")) continue;
      const nums = parts.map(Number);
      if (nums.some((x) => !Number.isFinite(x))) continue; // skip header lines gracefully
      if (expectedCols === 1) {
        for (const v of nums) rows.push(v);
      } else if (nums.length >= expectedCols) {
        rows.push(nums.slice(0, expectedCols));
      }
    }
    return rows;
  }

  const AUX_HEADER_RE = /^(?:nx|ny|nz|i|j|k|r|g|b|red|green|blue|intensity)$/i;
  const AXIS_HEADER_RE = /^([xyz])(?:[\s_-]*(?:\(|\[)?(mm|in|inch|inches|m|um|\u00b5m)(?:\)|\])?)?$/i;

  function normHeaderUnit(raw) {
    if (!raw) return null;
    const u = raw.toLowerCase();
    if (u === "in" || u === "inch" || u === "inches") return "in";
    if (u === "mm" || u === "m") return u;
    return "unsupported:" + u;
  }

  function parseOrderedXyzHeader(parts, expectedUnit) {
    if (!Array.isArray(parts) || parts.length < 3) return { isHeader: false };
    const wantAxes = ["x", "y", "z"];
    const units = [];
    for (let c = 0; c < 3; c++) {
      const m = AXIS_HEADER_RE.exec(parts[c]);
      if (!m || m[1].toLowerCase() !== wantAxes[c]) return { isHeader: false };
      units.push(normHeaderUnit(m[2]));
    }
    for (let c = 3; c < parts.length; c++) {
      if (!AUX_HEADER_RE.test(parts[c])) return { isHeader: false };
    }
    const anyUnit = units.some((u) => u !== null);
    if (anyUnit) {
      if (units.some((u) => u === null || u !== units[0] || u.startsWith("unsupported:"))) {
        return { isHeader: false, error: "Unsupported or inconsistent coordinate header units." };
      }
      if (expectedUnit && units[0] !== expectedUnit) {
        return {
          isHeader: false,
          error: `Header unit (${units[0]}) does not match expected unit (${expectedUnit}).`,
        };
      }
    }
    return { isHeader: true, headerUnit: units[0] || null };
  }

  function splitStrictDelimiter(line, delim) {
    if (delim === ";") {
      if (line.includes(",")) {
        return { ok: false, error: "mixed comma and semicolon delimiters (use '.' for decimals)" };
      }
      return { ok: true, parts: line.split(";").map((s) => s.trim()) };
    }
    if (delim === ",") {
      if (line.includes(";")) {
        return { ok: false, error: "mixed comma and semicolon delimiters" };
      }
      return { ok: true, parts: line.split(",").map((s) => s.trim()) };
    }
    if (line.includes(",") || line.includes(";")) {
      return { ok: false, error: "inconsistent delimiter in whitespace-separated point cloud" };
    }
    return { ok: true, parts: line.split(/\s+/).filter(Boolean) };
  }

  function parseStrictPointCloudRows(text, minRows, expectedUnit) {
    const need = typeof minRows === "number" ? minRows : 12;
    const rows = [];
    const lines = String(text || "").split(/\r?\n/);
    let sawHeader = false;
    let headerUnit = null;
    let fileDelim = null;
    let expectedCols = null;
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i].trim();
      if (!line || line.startsWith("#") || line.startsWith("//")) continue;
      if (fileDelim === null) {
        fileDelim = line.includes(";") ? ";" : line.includes(",") ? "," : "ws";
      }
      const splitRes = splitStrictDelimiter(line, fileDelim);
      if (!splitRes.ok) {
        return { ok: false, error: `Malformed point cloud row at line ${i + 1}: ${splitRes.error}.` };
      }
      const parts = splitRes.parts;
      const allFinite = parts.length >= 3 && parts.every((s) => s !== "" && Number.isFinite(Number(s)));
      // Only accept an explicit ordered X, Y, Z header with consistent & compatible units on row 1.
      if (!allFinite && rows.length === 0 && !sawHeader) {
        const hdr = parseOrderedXyzHeader(parts, expectedUnit || null);
        if (hdr.error) {
          return { ok: false, error: `Line ${i + 1}: ${hdr.error}` };
        }
        if (hdr.isHeader) {
          sawHeader = true;
          headerUnit = hdr.headerUnit;
          expectedCols = parts.length;
          continue;
        }
      }
      if (!allFinite) {
        return { ok: false, error: `Malformed point cloud row at line ${i + 1}: expected numeric X, Y, Z coordinates.` };
      }
      if (expectedCols === null) {
        expectedCols = parts.length;
      } else if (parts.length !== expectedCols) {
        return {
          ok: false,
          error: `Inconsistent column count at line ${i + 1}: expected ${expectedCols} columns, got ${parts.length}.`,
        };
      }
      rows.push([Number(parts[0]), Number(parts[1]), Number(parts[2])]);
    }
    if (rows.length < need) {
      return { ok: false, error: `Need at least ${need} valid numeric X Y Z rows.` };
    }
    return { ok: true, rows, headerUnit };
  }

  // ---------------------------------------------------------------- Interactive 3D Orbit Canvas
  const orbitInstances = new Set();
  function registerCanvasInstance(inst) {
    if (inst && typeof inst.render === "function") orbitInstances.add(inst);
  }
  function rerenderCanvases() {
    for (const o of orbitInstances) {
      if (o && typeof o.render === "function") o.render();
    }
  }

  class OrbitCanvas {
    constructor(canvas, drawSceneFn) {
      this.canvas = canvas;
      this.drawSceneFn = drawSceneFn;
      this.yaw = -0.68;
      this.pitch = 0.52;
      this.zoom = 1.0;
      this.dragging = false;
      this.lastX = 0;
      this.lastY = 0;
      orbitInstances.add(this);

      canvas.addEventListener("pointerdown", (ev) => {
        this.dragging = true;
        this.lastX = ev.clientX;
        this.lastY = ev.clientY;
        if (canvas.setPointerCapture) canvas.setPointerCapture(ev.pointerId);
      });
      canvas.addEventListener("pointermove", (ev) => {
        if (!this.dragging) return;
        const dx = ev.clientX - this.lastX;
        const dy = ev.clientY - this.lastY;
        this.lastX = ev.clientX;
        this.lastY = ev.clientY;
        this.yaw += dx * 0.0085;
        this.pitch = Math.max(-1.45, Math.min(1.45, this.pitch + dy * 0.0085));
        this.render();
      });
      const stop = () => { this.dragging = false; };
      canvas.addEventListener("pointerup", stop);
      canvas.addEventListener("pointercancel", stop);
      canvas.addEventListener("wheel", (ev) => {
        ev.preventDefault();
        this.zoom = Math.max(0.45, Math.min(3.5, this.zoom * (ev.deltaY < 0 ? 1.1 : 0.91)));
        this.render();
      }, { passive: false });
      window.addEventListener("resize", () => this.render());
      if (window.matchMedia) {
        window.matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => this.render());
      }
    }

    setPreset(name) {
      if (name === "iso") { this.yaw = -0.68; this.pitch = 0.52; this.zoom = 1.0; }
      else if (name === "top") { this.yaw = 0; this.pitch = 1.56; this.zoom = 1.05; }
      else if (name === "front") { this.yaw = 0; this.pitch = 0.02; this.zoom = 1.05; }
      else if (name === "side") { this.yaw = -1.57; this.pitch = 0.02; this.zoom = 1.05; }
      this.render();
    }

    project(pt, center, scale, w, h) {
      const x0 = pt[0] - center[0];
      const y0 = pt[1] - center[1];
      const z0 = pt[2] - center[2];
      const cy = Math.cos(this.yaw), sy = Math.sin(this.yaw);
      const cp = Math.cos(this.pitch), sp = Math.sin(this.pitch);
      // Z-up metrology frame -> screen X right, Y up
      const xr = x0 * cy - y0 * sy;
      const yr = x0 * sy + y0 * cy;
      const zr = z0;
      const sx = xr;
      const sy2 = zr * cp - yr * sp;
      const depth = yr * cp + zr * sp;
      const persp = 1.0 / Math.max(0.25, 1.0 - depth * 0.0022);
      return [w * 0.5 + sx * scale * this.zoom * persp, h * 0.52 - sy2 * scale * this.zoom * persp, depth];
    }

    render() {
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      const rect = this.canvas.getBoundingClientRect();
      const cssW = Math.max(260, Math.round(rect.width || 540));
      const cssH = Math.max(240, Math.round(rect.height || 380));
      if (this.canvas.width !== cssW * dpr || this.canvas.height !== cssH * dpr) {
        this.canvas.width = cssW * dpr;
        this.canvas.height = cssH * dpr;
      }
      const ctx = this.canvas.getContext("2d");
      if (!ctx) return;
      ctx.save();
      ctx.scale(dpr, dpr);
      const theme = getThemeColors();
      ctx.fillStyle = theme.paper;
      ctx.fillRect(0, 0, cssW, cssH);
      // Subtle drafting grid
      ctx.strokeStyle = theme.rule;
      ctx.globalAlpha = 0.35;
      ctx.lineWidth = 1;
      for (let x = 24; x < cssW; x += 24) { ctx.beginPath(); ctx.moveTo(x, 0); ctx.lineTo(x, cssH); ctx.stroke(); }
      for (let y = 24; y < cssH; y += 24) { ctx.beginPath(); ctx.moveTo(0, y); ctx.lineTo(cssW, y); ctx.stroke(); }
      ctx.globalAlpha = 1;
      this.drawSceneFn(ctx, cssW, cssH, theme, this);
      ctx.restore();
    }
  }

  // ---------------------------------------------------------------- Workbench App State
  let wasmModule = null;
  let wasmSha256 = "";
  const sharedState = {
    lastInspect: null,
    activeZipBytes: null,
    originalZipBytes: null,
    originalForm3Csv: null,
    activeZipName: "MM-BRKT-001-result-package.zip",
    pkgSource: null,
    pkgVersion: 0,
    inspectFailed: false,
    clearVerifyView: null,
    isTampered: false,
    setActivePackage(spec) {
      if (!spec || !spec.bytes) {
        sharedState.activeZipBytes = null;
        sharedState.originalZipBytes = null;
        sharedState.originalForm3Csv = null;
        sharedState.activeZipName = null;
        sharedState.pkgSource = null;
        sharedState.isTampered = false;
        sharedState.pkgVersion += 1;
        return;
      }
      const bytes = spec.bytes instanceof Uint8Array ? spec.bytes.slice() : new Uint8Array(spec.bytes);
      sharedState.activeZipBytes = bytes;
      sharedState.originalZipBytes = bytes.slice();
      sharedState.originalForm3Csv = spec.form3Csv != null ? spec.form3Csv : null;
      sharedState.activeZipName = spec.name || "result-package.zip";
      sharedState.pkgSource = spec.source || "upload";
      sharedState.isTampered = false;
      sharedState.pkgVersion += 1;
    },
  };

  const kernelListeners = [];
  let currentTabIdRef = "inspect";

  function notifyKernelListeners(entry) {
    for (const fn of kernelListeners) {
      try { fn(entry); } catch (_) { /* keep kernel call path fault-isolated */ }
    }
  }

  function callKernel(req, meta) {
    if (!wasmModule) {
      return { ok: false, error: "WASM kernel is still loading", ms: 0 };
    }
    const t0 = performance.now();
    const out = runKernelWasm(wasmModule, req);
    const ms = performance.now() - t0;
    let res;
    if (out.exitCode !== 0 || !out.response || !out.response.ok) {
      const msg = (out.response && out.response.message) || out.raw || "kernel error";
      res = { ok: false, error: msg, code: out.response && out.response.code, ms, raw: out.raw };
    } else {
      res = { ok: true, result: out.response.result, digest: out.response.result_digest, ms, raw: out.raw };
    }
    notifyKernelListeners({
      tabId: (meta && meta.tabId) || currentTabIdRef,
      source: (meta && meta.source) || "tab",
      req,
      out: res,
      ts: Date.now(),
    });
    return res;
  }

  // ---------------------------------------------------------------- Off-Thread WASM Worker & GPU Status (D-069)
  const runtimeCaps = {
    gpuBackend: "pending",
    gpuAdapter: "Probing…",
    workerMode: "Pending",
    workerReady: false,
  };
  let wasmWorker = null;
  let workerReadyPromise = null;
  let workerCallSeq = 0;
  const workerPending = new Map();

  function updateRuntimePill() {
    if (typeof document === "undefined") return;
    const pill = document.getElementById("wb-runtime-pill");
    if (!pill) return;
    const gpuTxt = runtimeCaps.gpuBackend === "webgpu"
      ? "3D: WebGPU"
      : (runtimeCaps.gpuBackend === "canvas2d" ? "3D: Canvas2D" : "3D: Probing…");
    const wrkTxt = "Worker: " + runtimeCaps.workerMode;
    pill.textContent = gpuTxt + " \u00b7 " + wrkTxt;
    pill.className = (runtimeCaps.gpuBackend === "webgpu" || runtimeCaps.workerReady) ? "pill ok" : "pill spec";
  }

  function getRuntimeCaps() {
    return Object.assign({}, runtimeCaps);
  }

  function setGpuStatus(info) {
    if (!info || typeof info !== "object") return;
    runtimeCaps.gpuBackend = info.backend || (info.supported ? "webgpu" : "canvas2d");
    runtimeCaps.gpuAdapter = String(info.adapterName || runtimeCaps.gpuBackend);
    updateRuntimePill();
  }

  function isSafeWorkerPath(u) {
    if (typeof u !== "string" || !u || u !== u.trim()) return false;
    if (/[\u0000-\u0020\u007f-\u009f\\]/.test(u)) return false;
    if (u.startsWith("//") || /^[a-z][a-z0-9+.-]*:/i.test(u)) return false;
    return true;
  }

  let lastWorkerUrl = null;
  function disableWasmWorker(reason, isTimeout) {
    runtimeCaps.workerReady = false;
    runtimeCaps.workerMode = reason || "Main thread";
    if (wasmWorker) {
      try { wasmWorker.terminate(); } catch (_) { /* ignore */ }
      wasmWorker = null;
    }
    const rejectMsg = isTimeout ? "worker_timeout" : runtimeCaps.workerMode;
    for (const [, pending] of workerPending) {
      clearTimeout(pending.timer);
      pending.reject(new Error(rejectMsg));
    }
    workerPending.clear();
    updateRuntimePill();
  }

  function initWasmWorker(workerUrl, compiled) {
    if (typeof Worker === "undefined" || !isSafeWorkerPath(workerUrl) || !compiled) {
      runtimeCaps.workerReady = false;
      runtimeCaps.workerMode = "Main thread";
      updateRuntimePill();
      return Promise.resolve(false);
    }
    lastWorkerUrl = workerUrl;
    runtimeCaps.workerMode = "Warming up…";
    updateRuntimePill();
    workerReadyPromise = new Promise((resolve) => {
      let settled = false;
      const done = (ok) => {
        if (!settled) {
          settled = true;
          resolve(ok);
        }
      };
      const initTimer = setTimeout(() => {
        if (!runtimeCaps.workerReady) {
          disableWasmWorker("Main thread (worker init timeout)", false);
          done(false);
        }
      }, 4000);
      try {
        const w = new Worker(workerUrl);
        wasmWorker = w;
        w.onmessage = (ev) => {
          const msg = ev && ev.data;
          if (!msg || typeof msg !== "object") return;
          if (msg.type === "ready") {
            clearTimeout(initTimer);
            runtimeCaps.workerReady = true;
            runtimeCaps.workerMode = "Off-thread (" + (msg.pool || 1) + " pool)";
            updateRuntimePill();
            done(true);
            return;
          }
          if (msg.type === "init_error") {
            clearTimeout(initTimer);
            disableWasmWorker("Main thread", false);
            done(false);
            return;
          }
          if (msg.type === "result") {
            const p = workerPending.get(msg.id);
            if (!p) return;
            workerPending.delete(msg.id);
            clearTimeout(p.timer);
            p.resolve(msg);
          }
        };
        w.onerror = () => {
          clearTimeout(initTimer);
          disableWasmWorker("Main thread", false);
          done(false);
        };
        w.postMessage({ type: "init", wasmModule: compiled });
      } catch (_) {
        clearTimeout(initTimer);
        disableWasmWorker("Main thread", false);
        done(false);
      }
    });
    return workerReadyPromise;
  }

  async function callKernelAsync(req, meta) {
    if (!wasmModule) {
      return { ok: false, error: "WASM kernel is still loading", ms: 0, viaWorker: false };
    }
    if (!wasmWorker && lastWorkerUrl && runtimeCaps.workerMode === "Worker reset (timed out)") {
      initWasmWorker(lastWorkerUrl, wasmModule);
    }
    if (!runtimeCaps.workerReady && workerReadyPromise) {
      await Promise.race([
        workerReadyPromise,
        new Promise((resolve) => setTimeout(resolve, 800)),
      ]);
    }
    if (wasmWorker && runtimeCaps.workerReady) {
      const id = ++workerCallSeq;
      const t0 = performance.now();
      try {
        const out = await new Promise((resolve, reject) => {
          const timer = setTimeout(() => {
            workerPending.delete(id);
            disableWasmWorker("Worker reset (timed out)", true);
            reject(new Error("worker_timeout"));
          }, 15000);
          workerPending.set(id, { resolve, reject, timer });
          wasmWorker.postMessage({ type: "call", id, req });
        });
        const ms = typeof out.ms === "number" ? out.ms : (performance.now() - t0);
        let res;
        if (out.exitCode !== 0 || !out.response || !out.response.ok) {
          const msg = (out.response && out.response.message) || out.raw || "kernel error";
          res = { ok: false, error: msg, code: out.response && out.response.code, ms, raw: out.raw, viaWorker: true };
        } else {
          res = { ok: true, result: out.response.result, digest: out.response.result_digest, ms, raw: out.raw, viaWorker: true };
        }
        notifyKernelListeners({
          tabId: (meta && meta.tabId) || currentTabIdRef,
          source: (meta && meta.source) || "tab",
          req,
          out: res,
          ts: Date.now(),
        });
        return res;
      } catch (err) {
        if (err && err.message === "worker_timeout") {
          return {
            ok: false,
            error: "Background computation timed out after 15 s — try a smaller input or reset.",
            code: "worker_timeout",
            ms: performance.now() - t0,
            viaWorker: true,
          };
        }
        // Fall through to main-thread pool only when worker transport failed to start.
      }
    }
    return Object.assign({ viaWorker: false }, callKernel(req, meta));
  }

  function renderKV(container, items) {
    container.textContent = "";
    const grid = el("div", { className: "lab-kv" });
    for (const [k, v, cls] of items) {
      grid.appendChild(
        el("div", { className: "kv-item" + (cls ? " " + cls : "") }, [
          el("span", { className: "kv-k", textContent: k }),
          el("strong", { className: "kv-v mono", textContent: v }),
        ])
      );
    }
    container.appendChild(grid);
  }

  // ---------------------------------------------------------------- Tab 1: Part Inspection & Reports
  function mountInspectTab(panel, switchToVerify) {
    const presets = [
      { id: "manifold_pass", label: "Aerospace Manifold (Conforms)", dx: 6, dy: 3, dr: 2, tilt: 0.05, saddle: 2, posTol: 0.050, flatTol: 0.025, diaTol: 0.020 },
      { id: "housing_fail_pos", label: "Bearing Housing (Position Fail)", dx: 32, dy: -14, dr: 7, tilt: 2.40, saddle: 4, posTol: 0.050, flatTol: 0.025, diaTol: 0.020 },
      { id: "valve_tight", label: "Hydraulic Valve (Tight Aerospace Tol)", dx: 8, dy: 4, dr: -5, tilt: 0.45, saddle: 9, posTol: 0.025, flatTol: 0.015, diaTol: 0.008 },
    ];
    let cur = Object.assign({}, presets[0]);
    let exaggerate = true;
    let customBorePts = null;
    let customRejected = false;
    let customRejectedMsg = "";
    let lastRes = null;

    const presetBar = el("div", { className: "lab-bar" });
    const verdictBar = el("div", { className: "wb-verdict" });
    const dlBar = el("div", { className: "wb-downloads" });
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D bracket and bore inspection viewport" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const charTableWrap = el("div", { className: "tbl" });
    const journalDetails = el("details", {}, [el("summary", { textContent: "SHA-256 Hash-Chained Semantic Journal (5 steps)" })]);
    const journalBody = el("div", { className: "tbl" });
    journalDetails.appendChild(journalBody);
    const csvDetails = el("details", {}, [el("summary", { textContent: "AS9102 Form 3 Starter CSV Preview" })]);
    const csvPre = el("pre", { className: "wb-pre" });
    csvDetails.appendChild(csvPre);

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes || !lastRes.geometry) return;
      const g = lastRes.geometry;
      const center = [50, 40, -10];
      const scale = Math.min(w, h) / 145;
      const P = (pt) => cam.project(pt, center, scale, w, h);

      // Draw translucent machined bracket wireframe (100 x 80 x 30 mm)
      const box = [
        [0, 0, 0], [100, 0, 0], [100, 80, 0], [0, 80, 0],
        [0, 0, -30], [100, 0, -30], [100, 80, -30], [0, 80, -30],
      ];
      const edges = [
        [0,1],[1,2],[2,3],[3,0], [4,5],[5,6],[6,7],[7,4], [0,4],[1,5],[2,6],[3,7],
      ];
      ctx.strokeStyle = theme.rule;
      ctx.lineWidth = 1.25;
      for (const [a, b] of edges) {
        const pa = P(box[a]), pb = P(box[b]);
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }

      // Highlight Datum A (+Z top), B (-Y front), C (-X left) labels
      const lbl = (pt, text, col) => {
        const p = P(pt);
        ctx.fillStyle = col;
        ctx.font = "600 11px ui-monospace, monospace";
        ctx.fillText(text, p[0] + 4, p[1] - 4);
      };
      lbl([50, 76, 1], "DATUM A (+Z)", theme.steel);
      lbl([50, -3, -15], "DATUM B (-Y)", theme.steel);
      lbl([-4, 40, -15], "DATUM C (-X)", theme.steel);

      // 3-2-1 DRF triad at drf_origin_mm
      const orig = g.drf_origin_mm || [0, 0, 0];
      const axes = g.drf_axes || [[1,0,0],[0,1,0],[0,0,1]];
      const po = P(orig);
      const axisCols = [theme.ruby, theme.ok, theme.steel];
      const axisLbls = ["X", "Y", "Z"];
      axes.forEach((ax, idx) => {
        const tip = [orig[0] + ax[0] * 18, orig[1] + ax[1] * 18, orig[2] + ax[2] * 18];
        const pt = P(tip);
        ctx.strokeStyle = axisCols[idx];
        ctx.lineWidth = 2.2;
        ctx.beginPath(); ctx.moveTo(po[0], po[1]); ctx.lineTo(pt[0], pt[1]); ctx.stroke();
        ctx.fillStyle = axisCols[idx];
        ctx.font = "700 11px ui-monospace, monospace";
        ctx.fillText(axisLbls[idx], pt[0] + 3, pt[1] + 3);
      });

      // Nominal bore circle rings (top & bottom) + nominal axis
      const nx = g.bore_nominal_xy_mm[0], ny = g.bore_nominal_xy_mm[1];
      const drawRing = (cx, cy, z, r, col, dashed) => {
        ctx.save();
        ctx.strokeStyle = col;
        ctx.lineWidth = dashed ? 1.2 : 1.8;
        if (dashed) ctx.setLineDash([4, 3]);
        ctx.beginPath();
        for (let k = 0; k <= 32; k++) {
          const th = (k / 32) * Math.PI * 2;
          const p = P([cx + r * Math.cos(th), cy + r * Math.sin(th), z]);
          if (k === 0) ctx.moveTo(p[0], p[1]); else ctx.lineTo(p[0], p[1]);
        }
        ctx.stroke();
        ctx.restore();
      };
      drawRing(nx, ny, -5, 10, theme.ink2, true);
      drawRing(nx, ny, -25, 10, theme.ink2, true);

      // Fitted bore axis (with optional visual exaggeration of shift/tilt relative to nominal)
      const ex = exaggerate ? 120 : 1;
      const exPt = (pt) => [nx + (pt[0] - nx) * ex, ny + (pt[1] - ny) * ex, pt[2]];
      const alo = P(exPt(g.bore_axis_lo_mm)), ahi = P(exPt(g.bore_axis_hi_mm));
      const nlo = P([nx, ny, -27]), nhi = P([nx, ny, -3]);
      ctx.strokeStyle = theme.ink2; ctx.lineWidth = 1.2; ctx.setLineDash([4, 3]);
      ctx.beginPath(); ctx.moveTo(nlo[0], nlo[1]); ctx.lineTo(nhi[0], nhi[1]); ctx.stroke();
      ctx.setLineDash([]);

      const posChar = lastRes.characteristics[2];
      const axisCol = posChar && posChar.outcome === "conforms" ? theme.ok : theme.ruby;
      ctx.strokeStyle = axisCol; ctx.lineWidth = 2.6;
      ctx.beginPath(); ctx.moveTo(alo[0], alo[1]); ctx.lineTo(ahi[0], ahi[1]); ctx.stroke();

      // Highlight GD&T driving axis end
      const drv = g.position_driving_end === 1 ? ahi : alo;
      ctx.strokeStyle = theme.ruby; ctx.lineWidth = 1.8;
      ctx.beginPath(); ctx.arc(drv[0], drv[1], 7, 0, Math.PI * 2); ctx.stroke();

      // Plot Datum A/B/C hits
      const drawHits = (pts, col, rPx) => {
        ctx.fillStyle = col;
        for (const p3 of pts) {
          const p = P(p3);
          ctx.beginPath(); ctx.arc(p[0], p[1], rPx, 0, Math.PI * 2); ctx.fill();
        }
      };
      drawHits(g.datum_a_mm, theme.steel, 2.5);
      drawHits(g.datum_b_mm, theme.steel, 2.2);
      drawHits(g.datum_c_mm, theme.steel, 2.2);

      // Plot Bore hits + radial residual needles
      const bpts = g.bore_points_mm;
      const bres = g.bore_residuals_um;
      for (let i = 0; i < bpts.length; i++) {
        const pt = bpts[i];
        const resUm = bres[i] || 0;
        const dx = pt[0] - nx, dy = pt[1] - ny;
        const rad = Math.hypot(dx, dy) || 1;
        const mag = exaggerate ? resUm * 0.08 : resUm * 0.001;
        const tip = [pt[0] + (dx / rad) * mag, pt[1] + (dy / rad) * mag, pt[2]];
        const p0 = P(pt), p1 = P(tip);
        const col = Math.abs(resUm) > 6 ? theme.ruby : Math.abs(resUm) > 3 ? theme.warn : theme.ok;
        ctx.strokeStyle = col; ctx.lineWidth = 1.5;
        ctx.beginPath(); ctx.moveTo(p0[0], p0[1]); ctx.lineTo(p1[0], p1[1]); ctx.stroke();
        ctx.fillStyle = col;
        ctx.beginPath(); ctx.arc(p0[0], p0[1], 3.2, 0, Math.PI * 2); ctx.fill();
      }
    });

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("span", { className: "mono", textContent: "3D Part & Bore Viewport (drag to orbit, scroll to zoom)" }),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
        el("label", { className: "lab-check" }, [
          el("input", {
            type: "checkbox",
            checked: true,
            onchange: (ev) => { exaggerate = ev.target.checked; orbit.render(); },
          }),
          "Exaggerate errors",
        ]),
      ]),
    ]);

    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    // Sliders for real-time geometry & tolerance tweaking
    const controlsBox = el("div", { className: "wb-controls-box" });
    const sliderSpecs = [
      { key: "dx", label: "Bore X Shift", unit: "\u00b5m", min: -60, max: 60, step: 1 },
      { key: "dy", label: "Bore Y Shift", unit: "\u00b5m", min: -60, max: 60, step: 1 },
      { key: "dr", label: "Radius Offset", unit: "\u00b5m", min: -25, max: 25, step: 1 },
      { key: "tilt", label: "Axis Tilt", unit: "mrad", min: 0, max: 4.0, step: 0.05 },
      { key: "saddle", label: "Datum A Warp", unit: "\u00b5m", min: 0, max: 20, step: 1 },
      { key: "posTol", label: "Position Tol", unit: "mm", min: 0.01, max: 0.12, step: 0.005 },
    ];
    const sliderRefs = {};
    const sliderGrid = el("div", { className: "wb-slider-grid" });
    for (const sp of sliderSpecs) {
      const valSpan = el("span", { textContent: "" });
      const inp = el("input", {
        type: "range",
        min: sp.min,
        max: sp.max,
        step: sp.step,
        value: cur[sp.key],
        "aria-label": sp.label,
        oninput: () => {
          cur[sp.key] = Number(inp.value);
          valSpan.textContent = cur[sp.key] + " " + sp.unit;
          runInspect();
        },
      });
      sliderRefs[sp.key] = { inp, valSpan, unit: sp.unit };
      sliderGrid.appendChild(
        el("div", { className: "wb-field" }, [
          el("label", {}, [el("span", { textContent: sp.label }), valSpan]),
          inp,
        ])
      );
    }

    // Custom CMM bore XYZ paste/upload drawer
    const customArea = el("textarea", {
      className: "lab-ta mono",
      rows: "4",
      placeholder: "Paste custom 3D CMM bore hits (X, Y, Z in mm, >= 6 rows), e.g.\n60.002, 40.000, -5.0\n50.000, 50.003, -5.0\n...",
      "aria-label": "Custom CMM bore XYZ points",
    });
    const customMsg = el("span", { className: "muted mono" });
    const customDrawer = el("details", {}, [
      el("summary", { textContent: "Paste custom CMM XYZ bore points (optional)" }),
      el("div", { className: "lab" }, [
        customArea,
        el("div", { className: "lab-bar" }, [
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: "Run on Pasted Points",
            onclick: () => {
              const parsed = parseStrictPointCloudRows(customArea.value, 6, "mm");
              if (!parsed.ok) {
                customBorePts = null;
                customRejected = true;
                customRejectedMsg = "Custom bore points rejected: " + parsed.error;
                customMsg.textContent = parsed.error;
                invalidateInspect(customRejectedMsg);
                return;
              }
              customBorePts = parsed.rows;
              customRejected = false;
              customRejectedMsg = "";
              customMsg.textContent = `Loaded ${parsed.rows.length} custom 3D hits.`;
              runInspect();
            },
          }),
          el("button", {
            type: "button",
            className: "wb-mini-btn",
            textContent: "Clear Custom Points",
            onclick: () => {
              customBorePts = null;
              customRejected = false;
              customRejectedMsg = "";
              customArea.value = "";
              customMsg.textContent = "";
              runInspect();
            },
          }),
          customMsg,
        ]),
      ]),
    ]);

    controlsBox.append(sliderGrid, customDrawer);

    const split = el("div", { className: "wb-split" }, [stage, controlsBox]);
    panel.append(presetBar, verdictBar, dlBar, split, charTableWrap, journalDetails, csvDetails);

    function syncSliders() {
      for (const sp of sliderSpecs) {
        sliderRefs[sp.key].inp.value = String(cur[sp.key]);
        sliderRefs[sp.key].valSpan.textContent = cur[sp.key] + " " + sp.unit;
      }
    }

    function renderPresetBar() {
      presetBar.textContent = "";
      for (const p of presets) {
        presetBar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (cur.id === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => {
              cur = Object.assign({}, p);
              customBorePts = null;
              customRejected = false;
              customRejectedMsg = "";
              customArea.value = "";
              customMsg.textContent = "";
              syncSliders();
              renderPresetBar();
              runInspect();
            },
          })
        );
      }
    }

    function invalidateInspect(errMsg) {
      lastRes = null;
      sharedState.lastInspect = null;
      sharedState.inspectFailed = true;
      if (sharedState.pkgSource === "inspect") {
        sharedState.setActivePackage(null);
        if (typeof sharedState.clearVerifyView === "function") {
          sharedState.clearVerifyView(
            "No active package — previous inspection failed. Drop a .zip file or click Load Sample Aerospace Package."
          );
        }
      }
      dlBar.textContent = "";
      charTableWrap.textContent = "";
      journalBody.textContent = "";
      csvPre.textContent = "";
      stageFoot.textContent = "";
      verdictBar.className = "wb-verdict bad";
      verdictBar.textContent = errMsg;
      orbit.render();
    }

    function runInspect() {
      if (customRejected) {
        invalidateInspect(customRejectedMsg || "Custom bore points rejected — fix points, clear them, or choose a preset.");
        return;
      }
      const reqParams = {
        preset: cur.id,
        bore_dx_um: cur.dx,
        bore_dy_um: cur.dy,
        bore_dr_um: cur.dr,
        bore_tilt_mrad: cur.tilt,
        datum_a_saddle_um: cur.saddle,
        position_limit_mm: String(cur.posTol),
        flatness_limit_mm: String(cur.flatTol),
        diameter_tol_mm: String(cur.diaTol),
        include_artifacts: true,
      };
      if (customBorePts) {
        reqParams.bore_points = customBorePts;
        reqParams.unit = "mm";
      }
      const res = callKernel({ op: "workbench.inspect_part", params: reqParams });
      if (!res.ok) {
        if (customBorePts) {
          customRejected = true;
          customRejectedMsg = "Inspection error: " + res.error;
        }
        invalidateInspect("Inspection error: " + res.error);
        return;
      }
      const r = res.result;
      lastRes = r;
      sharedState.lastInspect = r;
      sharedState.inspectFailed = false;
      const runZipBytes = base64ToBytes(r.package_zip_base64);
      const runZipName = `${r.part_number}-${r.serial_number}-package.zip`;
      const runForm3Csv = r.form3_csv;
      sharedState.setActivePackage({
        bytes: runZipBytes,
        name: runZipName,
        form3Csv: runForm3Csv,
        source: "inspect",
      });

      // Verdict bar
      verdictBar.className = "wb-verdict " + (r.all_conforms ? "ok" : "bad");
      verdictBar.textContent = "";
      verdictBar.append(
        el("div", {}, [
          el("strong", { textContent: `${r.overall_verdict} \u00b7 ${r.part_number} Rev ${r.revision} (${r.serial_number})` }),
          el("div", {
            className: "mono",
            textContent: `${r.dialect} \u00b7 ${r.verified_members} package members checked \u00b7 ${res.ms.toFixed(1)} ms in WASM`,
          }),
        ]),
        el("span", { className: "pill spec", textContent: "D-045 provisional interpretation" })
      );

      // Download bar (real PDF, Form 3 CSV, ZIP Result Package + Verify handoff — bound to immutable run bytes)
      const pdfBytes = base64ToBytes(r.pdf_base64);
      dlBar.textContent = "";
      dlBar.append(
        el("strong", { className: "mono", textContent: "Generated locally in WASM:" }),
        el("button", {
          type: "button",
          className: "wb-btn primary",
          textContent: `Download Inspection PDF (${(r.pdf_bytes / 1024).toFixed(1)} KB)`,
          onclick: () => triggerDownload(`${r.part_number}-${r.serial_number}-report.pdf`, pdfBytes, "application/pdf"),
        }),
        el("button", {
          type: "button",
          className: "wb-btn",
          textContent: "Download AS9102 Form 3 (.csv)",
          onclick: () => triggerDownload(`${r.part_number}-${r.serial_number}-form3.csv`, runForm3Csv, "text/csv;charset=utf-8"),
        }),
        el("button", {
          type: "button",
          className: "wb-btn",
          textContent: `Download Result Package (${(r.package_bytes / 1024).toFixed(1)} KB .zip)`,
          onclick: () => triggerDownload(runZipName, runZipBytes, "application/zip"),
        }),
        el("button", {
          type: "button",
          className: "wb-btn ok",
          textContent: "Verify & Tamper-Test Package \u2192",
          onclick: () => {
            sharedState.setActivePackage({
              bytes: runZipBytes,
              name: runZipName,
              form3Csv: runForm3Csv,
              source: "inspect",
            });
            switchToVerify(true);
          },
        })
      );

      // Characteristics table
      const tbody = el("tbody");
      for (const ch of r.characteristics) {
        const pillCls = ch.outcome === "conforms" ? "pill ok" : "pill red";
        tbody.appendChild(
          el("tr", {}, [
            el("td", { className: "mono", textContent: `${ch.balloon}` }),
            el("td", {}, [
              el("b", { textContent: ch.label }),
              el("br"),
              el("small", { className: "muted mono", textContent: ch.algorithm_id }),
            ]),
            el("td", { className: "mono", textContent: ch.requirement }),
            el("td", { className: "n", textContent: ch.formatted_mm }),
            el("td", {}, [el("span", { className: pillCls, textContent: ch.outcome.toUpperCase() })]),
          ])
        );
      }
      charTableWrap.textContent = "";
      charTableWrap.appendChild(
        el("table", {}, [
          el("thead", {}, [
            el("tr", {}, [
              el("th", { textContent: "#" }),
              el("th", { textContent: "Characteristic" }),
              el("th", { textContent: "Requirement" }),
              el("th", { textContent: "Measured" }),
              el("th", { textContent: "Verdict" }),
            ]),
          ]),
          tbody,
        ])
      );

      // Journal table
      const jBody = el("tbody");
      for (const j of r.journal) {
        jBody.appendChild(
          el("tr", {}, [
            el("td", { className: "mono", textContent: String(j.seq) }),
            el("td", { className: "mono", textContent: j.command_id }),
            el("td", { className: "mono", textContent: j.result_digest.slice(0, 23) + "\u2026" }),
            el("td", { className: "mono", textContent: j.entry_hash.slice(0, 23) + "\u2026" }),
          ])
        );
      }
      journalBody.textContent = "";
      journalBody.appendChild(
        el("table", {}, [
          el("thead", {}, [
            el("tr", {}, [
              el("th", { textContent: "Seq" }),
              el("th", { textContent: "Command" }),
              el("th", { textContent: "Result SHA-256" }),
              el("th", { textContent: "Chain Entry SHA-256" }),
            ]),
          ]),
          jBody,
        ])
      );

      csvPre.textContent = r.form3_csv;
      stageFoot.textContent = "";
      stageFoot.append(
        el("span", { textContent: `Bore RMS: ${fmt(r.geometry.bore_rms_um, 2)} \u00b5m \u00b7 Package SHA-256: ${r.package_digest.slice(0, 24)}\u2026` }),
        el("div", { className: "wb-legend" }, [
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot steel" }), "Datums A|B|C"]),
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot ok" }), "Within"]),
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot ruby" }), "High residual / Driving end"]),
        ])
      );
      orbit.render();
    }

    function runCleanSample() {
      customBorePts = null;
      customRejected = false;
      customRejectedMsg = "";
      customArea.value = "";
      customMsg.textContent = "";
      runInspect();
    }

    syncSliders();
    renderPresetBar();
    return { run: runInspect, runCleanSample, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 2: 3D Scan-to-CAD + ICP
  function mountScanTab(panel) {
    const presets = [
      { id: "stepped_block", label: "Stepped Aerospace Housing", tx: 0.85, ty: -0.60, tz: 0.45, rz: 2.8, tol: 25 },
      { id: "tapered_rib", label: "Tapered Machined Rib", tx: -0.70, ty: 0.55, tz: -0.35, rz: -2.2, tol: 30 },
    ];
    let cur = Object.assign({}, presets[0]);
    let metric = "point_to_plane";
    let lockZ = false;
    let showAfter = true;
    let lastRes = null;

    const bar = el("div", { className: "lab-bar" });
    const kpiWrap = el("div");
    const canvas = el("canvas", { className: "wb-canvas", "aria-label": "Interactive 3D scan-to-CAD colour map" });
    const stageFoot = el("div", { className: "wb-stage-foot" });
    const convSvgWrap = el("div", { className: "wb-chart-box" });
    const histSvgWrap = el("div", { className: "wb-chart-box" });

    const orbit = new OrbitCanvas(canvas, (ctx, w, h, theme, cam) => {
      if (!lastRes) return;
      const cad = lastRes.cad;
      const pts = showAfter ? lastRes.after_points_mm : lastRes.before_points_mm;
      const devs = showAfter ? lastRes.after_dev_um : lastRes.before_dev_um;
      const tol = lastRes.tol_um;

      // Bounding box center from CAD vertices
      let minX = 1e9, maxX = -1e9, minY = 1e9, maxY = -1e9, minZ = 1e9, maxZ = -1e9;
      for (const v of cad.vertices_mm) {
        if (v[0] < minX) minX = v[0]; if (v[0] > maxX) maxX = v[0];
        if (v[1] < minY) minY = v[1]; if (v[1] > maxY) maxY = v[1];
        if (v[2] < minZ) minZ = v[2]; if (v[2] > maxZ) maxZ = v[2];
      }
      const center = [(minX + maxX) * 0.5, (minY + maxY) * 0.5, (minZ + maxZ) * 0.5];
      const span = Math.max(maxX - minX, maxY - minY, maxZ - minZ) || 60;
      const scale = Math.min(w, h) / (span * 1.45);
      const P = (pt) => cam.project(pt, center, scale, w, h);

      // Painter-sort translucent CAD triangles (skip fill pass on very dense custom meshes to keep 60fps orbit).
      const projV = cad.vertices_mm.map(P);
      if (cad.triangles.length <= 1600) {
        const sortedTris = cad.triangles.map((t) => {
          const d = (projV[t[0]][2] + projV[t[1]][2] + projV[t[2]][2]) / 3;
          return { t, d };
        }).sort((a, b) => a.d - b.d);

        ctx.fillStyle = theme.sheet;
        ctx.globalAlpha = 0.55;
        for (const { t } of sortedTris) {
          const a = projV[t[0]], b = projV[t[1]], c = projV[t[2]];
          ctx.beginPath(); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); ctx.lineTo(c[0], c[1]); ctx.closePath();
          ctx.fill();
        }
        ctx.globalAlpha = 1.0;
      }

      // Crisp CAD wireframe edges
      ctx.strokeStyle = theme.ink;
      ctx.lineWidth = 1.15;
      for (const [a, b] of cad.edges) {
        const pa = projV[a], pb = projV[b];
        ctx.beginPath(); ctx.moveTo(pa[0], pa[1]); ctx.lineTo(pb[0], pb[1]); ctx.stroke();
      }

      // Painter-sort scan points colored by real fid-scan-cmp signed deviation
      const drawPts = pts.map((pt, idx) => ({ p: P(pt), dev: devs[idx] })).sort((a, b) => a.p[2] - b.p[2]);
      for (const item of drawPts) {
        ctx.fillStyle = item.dev == null ? theme.ink2 : devColor(item.dev, tol, theme);
        ctx.beginPath();
        ctx.arc(item.p[0], item.p[1], 3.4, 0, Math.PI * 2);
        ctx.fill();
        ctx.strokeStyle = theme.sheet;
        ctx.lineWidth = 0.7;
        ctx.stroke();
      }
    });

    const toggleAfterBtn = el("button", {
      type: "button",
      className: "wb-mini-btn active",
      textContent: "After SE(3) ICP",
      onclick: () => { showAfter = true; syncToggle(); orbit.render(); },
    });
    const toggleBeforeBtn = el("button", {
      type: "button",
      className: "wb-mini-btn",
      textContent: "Before Alignment (Raw)",
      onclick: () => { showAfter = false; syncToggle(); orbit.render(); },
    });
    function syncToggle() {
      toggleAfterBtn.classList.toggle("active", showAfter);
      toggleBeforeBtn.classList.toggle("active", !showAfter);
    }

    const camBar = el("div", { className: "wb-stage-bar" }, [
      el("div", { className: "lab-bar" }, [toggleAfterBtn, toggleBeforeBtn]),
      el("div", { className: "lab-bar" }, [
        ...["iso", "top", "front", "side"].map((v) =>
          el("button", { type: "button", className: "wb-mini-btn", textContent: v.toUpperCase(), onclick: () => orbit.setPreset(v) })
        ),
        el("button", {
          type: "button",
          className: "wb-mini-btn",
          textContent: "Download CSV",
          onclick: () => {
            if (!lastRes) return;
            const pts = showAfter ? lastRes.after_points_mm : lastRes.before_points_mm;
            const devs = showAfter ? lastRes.after_dev_um : lastRes.before_dev_um;
            const lines = ["x_mm,y_mm,z_mm,deviation_um,in_tolerance"];
            for (let i = 0; i < pts.length; i++) {
              const d = devs[i];
              lines.push(`${pts[i][0].toFixed(5)},${pts[i][1].toFixed(5)},${pts[i][2].toFixed(5)},${d == null ? "" : d.toFixed(3)},${d != null && Math.abs(d) <= lastRes.tol_um}`);
            }
            triggerDownload(`${lastRes.preset}-deviations.csv`, lines.join("\n") + "\n", "text/csv;charset=utf-8");
          },
        }),
      ]),
    ]);

    const stage = el("div", { className: "wb-stage" }, [camBar, canvas, stageFoot]);

    // Custom local .stl/.obj CAD + .xyz/.csv scan file uploads (zero upload, 100% browser RAM).
    let customCadB64 = null;
    let customCadName = null;
    let customCadUnit = "mm";
    let customScanPts = null;
    let customScanName = null;
    let customScanHeaderUnit = null;
    let customScanOrigCount = 0;
    let cadRejected = false;
    let scanRejected = false;
    let cadReadSeq = 0;
    let scanReadSeq = 0;
    const uploadNote = el("p", { className: "muted", textContent: "Optional: load your own watertight .stl/.obj CAD mesh (<= 512 KiB) and/or .xyz/.csv scan cloud locally." });
    const digestP = el("p", { className: "lab-digest mono" });

    function clearScanEvidence(title, msg) {
      lastRes = null;
      convSvgWrap.textContent = "";
      histSvgWrap.textContent = "";
      stageFoot.textContent = "";
      digestP.textContent = "";
      renderKV(kpiWrap, [[title, msg, "bad"]]);
      orbit.render();
    }

    const cadFileInp = el("input", { type: "file", accept: ".stl,.obj", className: "wb-file-input", "aria-label": "Load local STL or OBJ CAD mesh" });
    cadFileInp.addEventListener("change", async () => {
      const f = cadFileInp.files && cadFileInp.files[0];
      if (!f) return;
      const seq = ++cadReadSeq;
      if (f.size > 512 * 1024) {
        cadRejected = true;
        customCadB64 = null; customCadName = null;
        uploadNote.textContent = "CAD upload rejected (>512 KiB) — choose a valid file or click Clear Custom Files / a preset.";
        clearScanEvidence("CAD Upload", "File exceeds 512 KiB browser WASM limit.");
        return;
      }
      let u8;
      try {
        u8 = new Uint8Array(await f.arrayBuffer());
      } catch (_) {
        if (seq !== cadReadSeq) return;
        cadRejected = true;
        customCadB64 = null; customCadName = null;
        uploadNote.textContent = "CAD upload failed to read — choose a valid file or click Clear Custom Files / a preset.";
        clearScanEvidence("CAD Upload", "Could not read CAD file.");
        return;
      }
      if (seq !== cadReadSeq) return;
      if (u8.byteLength === 0) {
        cadRejected = true;
        customCadB64 = null; customCadName = null;
        uploadNote.textContent = "CAD upload rejected (empty file) — choose a valid file or click Clear Custom Files / a preset.";
        clearScanEvidence("CAD Upload", "CAD file is empty (0 bytes).");
        return;
      }
      cadRejected = false;
      customCadB64 = bytesToBase64(u8);
      customCadName = f.name;
      uploadNote.textContent = `Loaded local CAD: ${f.name} (${(u8.byteLength / 1024).toFixed(1)} KiB)${customScanName ? " + scan: " + customScanName : (scanRejected ? " (waiting for valid scan or Clear Custom Files)" : " (synthetic misaligned scan auto-sampled)")}`;
      renderBar();
      runScan();
    });

    const scanFileInp = el("input", { type: "file", accept: ".xyz,.csv,.txt,.asc", className: "wb-file-input", "aria-label": "Load local XYZ or CSV scan cloud" });
    scanFileInp.addEventListener("change", async () => {
      const f = scanFileInp.files && scanFileInp.files[0];
      if (!f) return;
      const seq = ++scanReadSeq;
      if (f.size > 512 * 1024) {
        scanRejected = true;
        customScanPts = null; customScanName = null; customScanHeaderUnit = null; customScanOrigCount = 0;
        uploadNote.textContent = "Scan upload rejected (>512 KiB) — choose a valid file or click Clear Custom Files / a preset.";
        clearScanEvidence("Scan Upload", "File exceeds 512 KiB browser WASM limit.");
        return;
      }
      let txt;
      try {
        txt = await f.text();
      } catch (_) {
        if (seq !== scanReadSeq) return;
        scanRejected = true;
        customScanPts = null; customScanName = null; customScanHeaderUnit = null; customScanOrigCount = 0;
        uploadNote.textContent = "Scan upload failed to read — choose a valid file or click Clear Custom Files / a preset.";
        clearScanEvidence("Scan Upload", "Could not read scan file.");
        return;
      }
      if (seq !== scanReadSeq) return;
      const parsed = parseStrictPointCloudRows(txt, 12, customCadUnit);
      if (!parsed.ok) {
        scanRejected = true;
        customScanPts = null; customScanName = null; customScanHeaderUnit = null; customScanOrigCount = 0;
        uploadNote.textContent = `Scan upload rejected (${parsed.error}) — choose a valid file or click Clear Custom Files / a preset.`;
        clearScanEvidence("Scan Upload", parsed.error);
        return;
      }
      scanRejected = false;
      customScanHeaderUnit = parsed.headerUnit || null;
      const allPts = parsed.rows;
      const pts = downsampleEvenly(allPts, MAX_SCAN_COMPARE_POINTS);
      customScanPts = pts;
      customScanOrigCount = allPts.length;
      customScanName = allPts.length > MAX_SCAN_COMPARE_POINTS
        ? `${f.name} (sampled ${pts.length} of ${allPts.length} pts evenly)`
        : `${f.name} (${pts.length} pts)`;
      uploadNote.textContent = `${customCadName ? "CAD: " + customCadName + " + " : ""}Loaded local scan: ${customScanName}`;
      runScan();
    });

    const cadUnitSel = el("select", { className: "lab-select", "aria-label": "CAD and scan units" }, [
      el("option", { value: "mm", textContent: "mm" }),
      el("option", { value: "in", textContent: "in" }),
      el("option", { value: "m", textContent: "m" }),
    ]);
    cadUnitSel.addEventListener("change", () => {
      customCadUnit = cadUnitSel.value;
      if (customScanPts && customScanHeaderUnit && customScanHeaderUnit !== customCadUnit) {
        scanRejected = true;
        clearScanEvidence("Unit Mismatch", `Scan header declares ${customScanHeaderUnit}, which conflicts with selected ${customCadUnit}.`);
        return;
      }
      if (customScanPts && customScanHeaderUnit === customCadUnit) {
        scanRejected = false;
      }
      if (customCadB64 || customScanPts) runScan();
    });

    // Controls
    const ctrl = el("div", { className: "wb-controls-box" });
    const metricSel = el("select", { className: "lab-select", "aria-label": "ICP metric" }, [
      el("option", { value: "point_to_plane", textContent: "Point-to-Plane ICP" }),
      el("option", { value: "point_to_point", textContent: "Point-to-Point ICP" }),
    ]);
    metricSel.addEventListener("change", () => { metric = metricSel.value; runScan(); });
    const lockZChk = el("input", {
      type: "checkbox",
      onchange: () => { lockZ = lockZChk.checked; if (lockZ) { cur.tz = 0; syncSliders(); } runScan(); },
    });

    const sGrid = el("div", { className: "wb-slider-grid" });
    const specs = [
      { key: "tx", label: "Initial Shift X", unit: "mm", min: -2.0, max: 2.0, step: 0.05 },
      { key: "ty", label: "Initial Shift Y", unit: "mm", min: -2.0, max: 2.0, step: 0.05 },
      { key: "tz", label: "Initial Shift Z", unit: "mm", min: -1.5, max: 1.5, step: 0.05 },
      { key: "rz", label: "Initial Yaw Z", unit: "deg", min: -6.0, max: 6.0, step: 0.2 },
      { key: "tol", label: "Profile Tol \u00b1", unit: "\u00b5m", min: 5, max: 100, step: 5 },
    ];
    let sliderTimer = null;
    function scheduleSliderScan(key) {
      // Shift/yaw sliders only synthesize misalignment on built-in presets; skip redundant runs on custom scans.
      if (customScanPts && key !== "tol") return;
      if (sliderTimer != null) { clearTimeout(sliderTimer); sliderTimer = null; }
      if (customScanPts && customScanPts.length > 600) {
        sliderTimer = setTimeout(() => { sliderTimer = null; runScan(); }, 45);
      } else {
        runScan();
      }
    }

    const refs = {};
    for (const sp of specs) {
      const vs = el("span");
      const inp = el("input", {
        type: "range", min: sp.min, max: sp.max, step: sp.step, value: cur[sp.key], "aria-label": sp.label,
        oninput: () => { cur[sp.key] = Number(inp.value); vs.textContent = cur[sp.key] + " " + sp.unit; scheduleSliderScan(sp.key); },
      });
      refs[sp.key] = { inp, vs, unit: sp.unit };
      sGrid.appendChild(el("div", { className: "wb-field" }, [el("label", {}, [el("span", { textContent: sp.label }), vs]), inp]));
    }
    const uploadDrawer = el("details", { className: "wb-drawer" }, [
      el("summary", { textContent: "Load your own .stl / .obj CAD & .xyz / .csv scan (zero upload)" }),
      uploadNote,
      el("div", { className: "wb-actions" }, [
        el("button", { type: "button", className: "wb-btn", textContent: "Choose .stl / .obj CAD", onclick: () => cadFileInp.click() }),
        el("button", { type: "button", className: "wb-btn", textContent: "Choose .xyz / .csv Scan", onclick: () => scanFileInp.click() }),
        el("label", { className: "lab-slider" }, ["Units:", cadUnitSel]),
        el("button", {
          type: "button",
          className: "wb-mini-btn",
          textContent: "Clear Custom Files",
          onclick: () => {
            cadReadSeq += 1;
            scanReadSeq += 1;
            cadRejected = false; scanRejected = false;
            customCadB64 = null; customCadName = null; customScanPts = null; customScanName = null; customScanHeaderUnit = null; customScanOrigCount = 0;
            cadFileInp.value = ""; scanFileInp.value = "";
            uploadNote.textContent = "Cleared — back to built-in CAD preset.";
            renderBar(); runScan();
          },
        }),
      ]),
      cadFileInp,
      scanFileInp,
    ]);
    ctrl.append(
      el("div", { className: "lab-controls" }, [
        el("label", { className: "lab-slider" }, ["Metric:", metricSel]),
        el("label", { className: "lab-check" }, [lockZChk, "Lock Z translation (DofLocks::Tz)"]),
      ]),
      sGrid,
      uploadDrawer
    );

    const charts = el("div", { className: "wb-charts" }, [convSvgWrap, histSvgWrap]);
    panel.append(bar, kpiWrap, el("div", { className: "wb-split" }, [stage, ctrl]), charts, digestP);

    function syncSliders() {
      for (const sp of specs) {
        refs[sp.key].inp.value = String(cur[sp.key]);
        refs[sp.key].vs.textContent = cur[sp.key] + " " + sp.unit;
      }
    }

    function renderBar() {
      bar.textContent = "";
      for (const p of presets) {
        bar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (!customCadB64 && cur.id === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => {
              cadReadSeq += 1;
              scanReadSeq += 1;
              cadRejected = false; scanRejected = false;
              customCadB64 = null; customCadName = null; customScanPts = null; customScanName = null; customScanHeaderUnit = null; customScanOrigCount = 0;
              cadFileInp.value = ""; scanFileInp.value = "";
              cur = Object.assign({}, p); syncSliders(); renderBar(); runScan();
            },
          })
        );
      }
      if (customCadName) {
        bar.appendChild(el("span", { className: "pill ok", textContent: "Custom CAD: " + customCadName }));
      }
    }

    function drawConvChart(conv) {
      convSvgWrap.textContent = "";
      convSvgWrap.appendChild(el("span", { className: "wb-chart-title", textContent: "ICP Convergence (RMS \u00b5m per iteration)" }));
      const W = 380, H = 150, pad = 34;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "ICP RMS convergence curve" });
      if (!conv || !conv.length) { convSvgWrap.appendChild(svg); return; }
      const maxR = Math.max(...conv.map((c) => c.rms_um), 1);
      const xOf = (i) => pad + (conv.length === 1 ? (W - 2 * pad) / 2 : (i / (conv.length - 1)) * (W - 2 * pad));
      const yOf = (r) => H - pad - (r / maxR) * (H - 2 * pad);
      svg.appendChild(sel("line", { x1: pad, y1: H - pad, x2: W - pad, y2: H - pad, class: "svg-axis" }));
      svg.appendChild(sel("line", { x1: pad, y1: pad, x2: pad, y2: H - pad, class: "svg-axis" }));
      let d = "";
      conv.forEach((c, i) => {
        const x = xOf(i), y = yOf(c.rms_um);
        d += (i === 0 ? "M" : "L") + x.toFixed(1) + "," + y.toFixed(1);
      });
      svg.appendChild(sel("path", { d, class: "svg-fit" }));
      conv.forEach((c, i) => {
        svg.appendChild(sel("circle", { cx: xOf(i), cy: yOf(c.rms_um), r: 3.2, class: "svg-pt" }));
      });
      svg.appendChild(sel("text", { x: 4, y: pad + 4, class: "svg-cap" }, fmt(maxR, 0)));
      svg.appendChild(sel("text", { x: 4, y: H - pad, class: "svg-cap" }, "0"));
      svg.appendChild(sel("text", { x: pad, y: H - 8, class: "svg-cap" }, `iter 1..${conv.length} \u00b7 final ${fmt(conv[conv.length - 1].rms_um, 2)} \u00b5m`));
      convSvgWrap.appendChild(svg);
    }

    function drawDevHist(hist, tolUm) {
      histSvgWrap.textContent = "";
      histSvgWrap.appendChild(el("span", { className: "wb-chart-title", textContent: "Aligned Deviation Histogram (fid-stats sturges@1)" }));
      const W = 380, H = 150, pad = 34;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "Signed deviation histogram" });
      if (!hist || !hist.edges_um || hist.counts.length === 0) { histSvgWrap.appendChild(svg); return; }
      const edges = hist.edges_um, counts = hist.counts;
      const lo = Math.min(edges[0], -tolUm), hi = Math.max(edges[edges.length - 1], tolUm);
      const span = Math.max(hi - lo, 1e-6);
      const maxC = Math.max(...counts, 1);
      const xOf = (v) => pad + ((v - lo) / span) * (W - 2 * pad);
      const yOf = (c) => H - pad - (c / maxC) * (H - 2 * pad);
      svg.appendChild(sel("rect", { x: xOf(-tolUm), y: pad, width: Math.max(1, xOf(tolUm) - xOf(-tolUm)), height: H - 2 * pad, class: "svg-accept" }));
      for (let i = 0; i < counts.length; i++) {
        const x0 = xOf(edges[i]), x1 = xOf(edges[i + 1]);
        const y = yOf(counts[i]);
        svg.appendChild(sel("rect", { x: x0, y, width: Math.max(1, x1 - x0 - 1), height: H - pad - y, class: "svg-bar" }));
      }
      svg.appendChild(sel("line", { x1: xOf(0), y1: pad, x2: xOf(0), y2: H - pad, class: "svg-center" }));
      svg.appendChild(sel("text", { x: pad, y: H - 8, class: "svg-cap" }, `${fmt(lo, 1)} \u00b5m`));
      svg.appendChild(sel("text", { x: W - pad - 52, y: H - 8, class: "svg-cap" }, `${fmt(hi, 1)} \u00b5m`));
      histSvgWrap.appendChild(svg);
    }

    function runScan() {
      if (cadRejected || scanRejected) {
        clearScanEvidence("Scan Blocked", "Previous upload failed validation — choose a valid file or click Clear Custom Files / a preset.");
        return;
      }
      const scanParams = {
        preset: cur.id,
        metric,
        lock_z: lockZ,
        tx_mm: cur.tx,
        ty_mm: cur.ty,
        tz_mm: cur.tz,
        rz_deg: cur.rz,
        tol_um: cur.tol,
      };
      if (customCadB64) {
        scanParams.cad_mesh_base64 = customCadB64;
        scanParams.cad_unit = customCadUnit;
        scanParams.cad_file_name = customCadName || "uploaded.stl";
      }
      if (customScanPts) {
        scanParams.scan_points = customScanPts;
        scanParams.unit = customCadUnit;
      }
      const res = callKernel({ op: "workbench.scan_compare", params: scanParams });
      if (!res.ok) {
        if (customCadB64) { cadRejected = true; customCadB64 = null; customCadName = null; }
        clearScanEvidence("Scan Error", res.error);
        return;
      }
      const r = res.result;
      lastRes = r;
      const b = r.before_stats, a = r.after_stats, icp = r.icp;
      const drop = a.rms_um > 1e-6 ? (b.rms_um / a.rms_um) : 1;
      const isSampled = Boolean(customScanPts && customScanOrigCount > customScanPts.length);
      const allInTol = Boolean(!isSampled && icp.converged && a.no_match === 0 && a.valid > 0 && a.in_tol_count === a.valid);
      const tolClass = allInTol ? "ok" : (isSampled && a.in_tol_count === a.valid && icp.converged && a.no_match === 0 ? "warn" : (!icp.converged || a.no_match > 0 ? "warn" : "bad"));
      const coverageNote = a.no_match > 0 ? `, ${a.no_match} unmatched` : "";
      const sampleNote = isSampled ? ` · sampled ${customScanPts.length} of ${customScanOrigCount} pts` : "";
      // Never round a confirmed non-conforming scan (e.g. 4999/5000 = 99.98%) up to a misleading 100.0%.
      const inTolPctStr = (a.valid > 0 && a.in_tol_count < a.valid && a.in_tol_pct >= 99.95)
        ? "<100.0"
        : fmt(a.in_tol_pct, 1);
      renderKV(kpiWrap, [
        ["RMS Before \u2192 After", `${fmt(b.rms_um, 1)} \u2192 ${fmt(a.rms_um, 2)} \u00b5m (${drop.toFixed(1)}\u00d7)`, icp.converged ? "ok" : "warn"],
        ["Tolerance Check", `${a.in_tol_count}/${a.valid} within \u00b1${fmt(r.tol_um, 0)} \u00b5m (${inTolPctStr}%${coverageNote}${sampleNote})`, tolClass],
        ["Min / Max Signed Dev", `${fmt(a.min_um, 1)} / ${a.max_um >= 0 ? "+" : ""}${fmt(a.max_um, 1)} \u00b5m`],
        ["P5 / Mean / P95", `${fmt(a.p5_um, 1)} / ${fmt(a.mean_um, 1)} / ${fmt(a.p95_um, 1)} \u00b5m`],
        ["SE(3) ICP Status", `${icp.status} (${icp.iterations} iters, ${res.ms.toFixed(1)} ms)`, icp.converged ? "ok" : "bad"],
        ["Condition # / Weakest DoF", `${icp.condition_number != null ? fmt(icp.condition_number, 1) : "\u2014"} \u00b7 ${icp.weakest_dof}`],
      ]);
      drawConvChart(icp.convergence);
      drawDevHist(r.histogram, r.tol_um);
      stageFoot.textContent = "";
      stageFoot.append(
        el("span", { textContent: `Recovered shift: (${fmt(icp.translation_mm[0], 3)}, ${fmt(icp.translation_mm[1], 3)}, ${fmt(icp.translation_mm[2], 3)}) mm \u00b7 ${r.point_count} scan pts` }),
        el("div", { className: "wb-legend" }, [
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot steel" }), `-${fmt(r.tol_um, 0)} \u00b5m`]),
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot ok" }), "0 \u00b5m"]),
          el("span", { className: "wb-sw" }, [el("span", { className: "wb-dot ruby" }), `+${fmt(r.tol_um, 0)} \u00b5m`]),
        ])
      );
      digestP.textContent = `DeviationField SHA-256: ${r.after_field_digest} \u00b7 ICP History: ${icp.history_digest.slice(0, 24)}\u2026`;
      orbit.render();
    }

    syncSliders();
    renderBar();
    return { run: runScan, renderCanvas: () => orbit.render() };
  }

  // ---------------------------------------------------------------- Tab 3: Form, Fit & SPC
  function mountFormSpcTab(panel, onSubModeChange) {
    let subMode = "form"; // "form" | "spc"
    const modeBar = el("div", { className: "lab-bar" });
    const formWrap = el("div", { className: "lab" });
    const spcWrap = el("div", { className: "lab" });
    panel.append(modeBar, formWrap, spcWrap);

    function setSubMode(m, opts) {
      subMode = m === "spc" ? "spc" : "form";
      formWrap.hidden = subMode !== "form";
      spcWrap.hidden = subMode !== "spc";
      renderModeBar();
      if (typeof onSubModeChange === "function") onSubModeChange(subMode, opts);
      if (subMode === "form") runForm();
      else runSpc();
    }
    function renderModeBar() {
      modeBar.textContent = "";
      modeBar.append(
        el("button", { type: "button", className: "lab-btn" + (subMode === "form" ? " active" : ""), textContent: "Exact Minimum-Zone Form vs LSQ (fid-fit + fid-kdec)", onclick: () => setSubMode("form") }),
        el("button", { type: "button", className: "lab-btn" + (subMode === "spc" ? " active" : ""), textContent: "SPC Capability & Run Rules (fid-stats)", onclick: () => setSubMode("spc") })
      );
    }

    // ---- Form & Fit Sub-panel ----
    const genCircleSample = () => {
      const lines = [];
      for (let k = 0; k < 24; k++) {
        const th = (k / 24) * Math.PI * 2;
        const r = 10.0 + 0.018 * Math.cos(3 * th) + 0.008 * Math.sin(2 * th);
        lines.push(`${(r * Math.cos(th)).toFixed(5)}, ${(r * Math.sin(th)).toFixed(5)}`);
      }
      return lines.join("\n");
    };
    const genPlaneSample = () => {
      const lines = [];
      for (let ix = 0; ix < 4; ix++) {
        for (let iy = 0; iy < 4; iy++) {
          const z = 0.014 * (ix - 1.5) * (iy - 1.5) + 0.004 * Math.sin(ix + iy);
          lines.push(`${(ix * 20).toFixed(2)}, ${(iy * 20).toFixed(2)}, ${z.toFixed(5)}`);
        }
      }
      return lines.join("\n");
    };
    const genCylSample = () => {
      const lines = [];
      for (let iz = 0; iz < 4; iz++) {
        const z = iz * 10;
        for (let k = 0; k < 10; k++) {
          const th = (k / 10) * Math.PI * 2 + iz * 0.13;
          const r = 10.0 + 0.018 * Math.cos(3 * th) + 0.007 * Math.sin(2 * th + 0.4) + 0.004 * (iz - 1.5);
          lines.push(`${(r * Math.cos(th)).toFixed(5)}, ${(r * Math.sin(th)).toFixed(5)}, ${z.toFixed(2)}`);
        }
      }
      return lines.join("\n");
    };

    const formPresets = {
      circle2d: { label: "Circle Roundness (2D)", cols: 2, tol: "0.050", u: "0.004", text: genCircleSample() },
      plane: { label: "Plane Flatness (3D)", cols: 3, tol: "0.065", u: "0.005", text: genPlaneSample() },
      cylinder: { label: "Cylinder Cylindricity (3D)", cols: 3, tol: "0.055", u: "0.005", text: genCylSample() },
    };
    let formFeat = "circle2d";
    let formUnit = "mm";

    const featBar = el("div", { className: "lab-bar" });
    const unitSel = el("select", { className: "lab-select", "aria-label": "Length unit" }, [
      el("option", { value: "mm", textContent: "mm" }),
      el("option", { value: "in", textContent: "in" }),
    ]);
    unitSel.addEventListener("change", () => { formUnit = unitSel.value; runForm(); });
    const tolInp = el("input", { type: "number", step: "0.001", value: formPresets.circle2d.tol, "aria-label": "Form tolerance" });
    const uInp = el("input", { type: "number", step: "0.001", value: formPresets.circle2d.u, "aria-label": "Expanded uncertainty U" });
    const ruleSel = el("select", { className: "lab-select", "aria-label": "Decision rule" }, [
      el("option", { value: "dr:guard-band(r=1)@1", textContent: "ISO 14253-1 Guard Band (r=1)" }),
      el("option", { value: "dr:simple-acceptance@1", textContent: "Simple Acceptance (r=0)" }),
      el("option", { value: "dr:iso14253-1:2017/default@1", textContent: "Probabilistic (refuses without PDF)" }),
    ]);
    const formTa = el("textarea", { className: "lab-ta mono", rows: "7", value: formPresets.circle2d.text, "aria-label": "Measured point coordinates" });
    const formKpi = el("div");
    const formPlot = el("div", { className: "wb-chart-box" });
    const formDigest = el("p", { className: "lab-digest mono" });

    const formCtrl = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { textContent: "Unit" }), unitSel]),
        el("div", { className: "wb-field" }, [el("label", { textContent: "Form Tolerance" }), tolInp]),
        el("div", { className: "wb-field" }, [el("label", { textContent: "Expanded U (blank = UEC-0)" }), uInp]),
        el("div", { className: "wb-field" }, [el("label", { textContent: "Decision Rule (fid-kdec)" }), ruleSel]),
      ]),
      el("div", { className: "wb-field" }, [
        el("label", { textContent: "Paste raw CMM coordinates (X, Y or X, Y, Z — space or comma separated)" }),
        formTa,
      ]),
      el("div", { className: "lab-bar" }, [
        el("button", { type: "button", className: "wb-btn primary", textContent: "Compute LSQ vs Minimum-Zone", onclick: () => runForm() }),
      ]),
    ]);
    formWrap.append(featBar, formKpi, el("div", { className: "wb-split" }, [formPlot, formCtrl]), formDigest);

    function renderFeatBar() {
      featBar.textContent = "";
      for (const [k, fp] of Object.entries(formPresets)) {
        featBar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (formFeat === k ? " active" : ""),
            textContent: fp.label,
            onclick: () => {
              formFeat = k;
              formTa.value = fp.text;
              tolInp.value = fp.tol;
              uInp.value = fp.u;
              renderFeatBar();
              runForm();
            },
          })
        );
      }
    }

    function drawFormPlot(r) {
      formPlot.textContent = "";
      formPlot.appendChild(el("span", { className: "wb-chart-title", textContent: "Per-Point Residuals: LSQ (dashed) vs Exact Minimum-Zone (solid, ruby = active-set contacts)" }));
      const W = 460, H = 220, pad = 38;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "LSQ vs Minimum-Zone residual plot" });
      const ls = r.lsq_residuals || [], mz = r.mz_residuals || [];
      const crits = new Set(r.critical_points || []);
      const all = ls.concat(mz);
      const maxAbs = Math.max(...all.map(Math.abs), 1e-6);
      const xOf = (i) => pad + (ls.length <= 1 ? (W - 2 * pad) / 2 : (i / (ls.length - 1)) * (W - 2 * pad));
      const yOf = (v) => H * 0.5 - (v / (maxAbs * 1.15)) * (H * 0.5 - pad);
      svg.appendChild(sel("line", { x1: pad, y1: yOf(0), x2: W - pad, y2: yOf(0), class: "svg-axis" }));
      const halfMz = (r.mz_form_width || 0) * 0.5;
      svg.appendChild(sel("rect", { x: pad, y: yOf(halfMz), width: W - 2 * pad, height: Math.max(1, yOf(-halfMz) - yOf(halfMz)), class: "svg-accept" }));
      const pathOf = (arr) => arr.map((v, i) => (i === 0 ? "M" : "L") + xOf(i).toFixed(1) + "," + yOf(v).toFixed(1)).join("");
      if (ls.length) svg.appendChild(sel("path", { d: pathOf(ls), class: "svg-dash" }));
      if (mz.length) svg.appendChild(sel("path", { d: pathOf(mz), class: "svg-fit" }));
      mz.forEach((v, i) => {
        const isCrit = crits.has(i);
        svg.appendChild(sel("circle", { cx: xOf(i), cy: yOf(v), r: isCrit ? 4.8 : 2.8, class: isCrit ? "svg-pt outlier" : "svg-pt" }));
      });
      svg.appendChild(sel("text", { x: 4, y: pad, class: "svg-cap" }, `+${fmt(maxAbs, 4)}`));
      svg.appendChild(sel("text", { x: 4, y: H - pad + 4, class: "svg-cap" }, `-${fmt(maxAbs, 4)}`));
      svg.appendChild(sel("text", { x: pad, y: H - 8, class: "svg-cap" }, `MZ = ${fmt(r.mz_form_width, 5)} ${r.unit} \u00b7 contacts: [${(r.critical_points || []).join(", ")}]`));
      formPlot.appendChild(svg);
    }

    function runForm() {
      const cols = formPresets[formFeat].cols;
      const pts = parseNumericTable(formTa.value, cols);
      if (pts.length < 4) {
        renderKV(formKpi, [["Input Error", `Paste at least 4 rows of ${cols} numbers.`, "bad"]]);
        return;
      }
      const p = { feature: formFeat, unit: formUnit, points: pts, rule_ref: ruleSel.value };
      const tVal = Number(tolInp.value);
      if (Number.isFinite(tVal) && tVal > 0) p.tolerance = tVal;
      const uVal = Number(uInp.value);
      if (uInp.value.trim() !== "" && Number.isFinite(uVal) && uVal > 0) p.expanded_u = uVal;
      const res = callKernel({ op: "workbench.form_fit", params: p });
      if (!res.ok) {
        renderKV(formKpi, [["Kernel Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      const rows = [
        ["LSQ Form Width", `${fmt(r.lsq_form_width, 5)} ${r.unit}`],
        ["Exact Minimum-Zone Width", `${fmt(r.mz_form_width, 5)} ${r.unit}`, "ok"],
        ["MZ Reduction vs LSQ", `-${fmt(r.form_savings, 5)} ${r.unit} (${fmt(r.form_savings_pct, 1)}%)`, r.form_savings > 0 ? "ok" : ""],
        ["Active-Set Contacts", `[${(r.critical_points || []).join(", ")}] (${r.mz_certified ? "global bound proven" : "local"})`],
      ];
      if (r.mcc_diameter != null) {
        rows.push(["LSQ / MCC Diameter", `${fmt(r.lsq_diameter, 5)} / ${fmt(r.mcc_diameter, 5)} ${r.unit}`]);
      } else if (r.tan_max_depth != null) {
        rows.push(["Tangential Datum Depth", `${fmt(r.tan_max_depth, 5)} ${r.unit} (rocking: ${r.tan_rocking})`]);
      } else if (r.lsq_diameter != null) {
        rows.push(["LSQ / MZ Diameter", `${fmt(r.lsq_diameter, 5)} / ${fmt(r.mz_diameter, 5)} ${r.unit}`]);
      }
      if (r.decision_lsq && r.decision_mz) {
        const cls = r.decision_mz.outcome === "CONFORMS" ? "ok" : r.decision_mz.outcome === "NONCONFORMS" ? "bad" : "warn";
        rows.push(["Verdict (LSQ \u2192 MZ)", `${r.decision_lsq.outcome} \u2192 ${r.decision_mz.outcome}`, cls]);
      }
      renderKV(formKpi, rows);
      drawFormPlot(r);
      formDigest.textContent = `${r.mz_algorithm_id} \u00b7 ${r.standards_ref} \u00b7 D-045 provisional \u00b7 ${res.ms.toFixed(1)} ms \u00b7 ${res.digest}`;
    }

    [tolInp, uInp, ruleSel].forEach((n) => n.addEventListener("change", runForm));

    // ---- SPC Capability & Run-Rules Sub-panel ----
    const spcPresets = [
      {
        id: "capable",
        label: "Capable Centered Lot (Cpk > 1.5)",
        lsl: 19.980, usl: 20.020,
        vals: [20.001, 19.998, 20.002, 19.999, 20.000, 20.003, 19.997, 20.001, 19.999, 20.002,
               19.998, 20.000, 20.002, 19.999, 20.001, 19.997, 20.000, 20.003, 19.998, 20.001,
               20.002, 19.999, 20.000, 19.998, 20.001],
      },
      {
        id: "trend",
        label: "Tool-Wear Drift (Nelson Trend)",
        lsl: 19.980, usl: 20.020,
        vals: [20.001, 19.999, 20.002, 19.998, 20.000, 20.001, 19.999, 20.000, 19.998, 20.001,
               19.999, 20.000, 19.997, 19.999, 20.001, 20.003, 20.005, 20.007, 20.009, 20.012],
      },
      {
        id: "shift",
        label: "Fixture Shift (Low Cpk + WE Rule)",
        lsl: 19.980, usl: 20.020,
        vals: [19.999, 20.001, 19.998, 20.000, 20.002, 19.999, 20.001, 20.000,
               20.011, 20.013, 20.010, 20.014, 20.012, 20.015, 20.013, 20.016, 20.014, 20.018, 20.017, 20.021],
      },
    ];
    let curSpc = spcPresets[1];
    const spcBar = el("div", { className: "lab-bar" });
    const spcKpi = el("div");
    const lslInp = el("input", { type: "number", step: "0.001", value: curSpc.lsl, "aria-label": "Lower Spec Limit" });
    const uslInp = el("input", { type: "number", step: "0.001", value: curSpc.usl, "aria-label": "Upper Spec Limit" });
    const spcRuleSel = el("select", { className: "lab-select", "aria-label": "SPC rule set" }, [
      el("option", { value: "nelson", textContent: "nelson@1 (8 rules)" }),
      el("option", { value: "western_electric", textContent: "western_electric@1 (4 rules)" }),
      el("option", { value: "beyond_limits", textContent: "beyond_limits@1 (3-sigma)" }),
    ]);
    const spcTa = el("textarea", { className: "lab-ta mono", rows: "5", value: curSpc.vals.join(", "), "aria-label": "Measured SPC readings" });
    const spcChartBox = el("div", { className: "wb-chart-box" });
    const spcHistBox = el("div", { className: "wb-chart-box" });
    const spcViolWrap = el("div", { className: "tbl" });
    const spcDigest = el("p", { className: "lab-digest mono" });

    const spcCtrl = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { textContent: "LSL (mm)" }), lslInp]),
        el("div", { className: "wb-field" }, [el("label", { textContent: "USL (mm)" }), uslInp]),
        el("div", { className: "wb-field" }, [el("label", { textContent: "Run-Rule Set (fid-stats)" }), spcRuleSel]),
      ]),
      el("div", { className: "wb-field" }, [
        el("label", { textContent: "Paste inspection sequence (comma, space, or newline separated)" }),
        spcTa,
      ]),
      el("div", { className: "lab-bar" }, [
        el("button", { type: "button", className: "wb-btn primary", textContent: "Analyze Capability & Run Rules", onclick: () => runSpc() }),
      ]),
    ]);
    spcWrap.append(spcBar, spcKpi, el("div", { className: "wb-charts" }, [spcChartBox, spcHistBox]), spcCtrl, spcViolWrap, spcDigest);

    function renderSpcBar() {
      spcBar.textContent = "";
      for (const p of spcPresets) {
        spcBar.appendChild(
          el("button", {
            type: "button",
            className: "lab-btn" + (curSpc.id === p.id ? " active" : ""),
            textContent: p.label,
            onclick: () => {
              curSpc = p;
              lslInp.value = String(p.lsl);
              uslInp.value = String(p.usl);
              spcTa.value = p.vals.join(", ");
              renderSpcBar();
              runSpc();
            },
          })
        );
      }
    }

    function drawIChart(r) {
      spcChartBox.textContent = "";
      spcChartBox.appendChild(el("span", { className: "wb-chart-title", textContent: "Individuals Run Chart (UCL / CL / LCL; ruby = rule violation)" }));
      const W = 420, H = 180, pad = 42;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "SPC Individuals control chart" });
      const vals = r.values || [];
      const badIdx = new Set((r.violations || []).map((v) => v.index));
      const lo = Math.min(r.min, r.lcl, r.lsl), hi = Math.max(r.max, r.ucl, r.usl);
      const span = Math.max(hi - lo, 1e-9);
      const xOf = (i) => pad + (vals.length <= 1 ? (W - 2 * pad) / 2 : (i / (vals.length - 1)) * (W - 2 * pad));
      const yOf = (v) => H - pad - ((v - lo) / span) * (H - 2 * pad);
      svg.appendChild(sel("line", { x1: pad, y1: yOf(r.ucl), x2: W - pad, y2: yOf(r.ucl), class: "svg-bad" }));
      svg.appendChild(sel("line", { x1: pad, y1: yOf(r.cl), x2: W - pad, y2: yOf(r.cl), class: "svg-clean" }));
      svg.appendChild(sel("line", { x1: pad, y1: yOf(r.lcl), x2: W - pad, y2: yOf(r.lcl), class: "svg-bad" }));
      const d = vals.map((v, i) => (i === 0 ? "M" : "L") + xOf(i).toFixed(1) + "," + yOf(v).toFixed(1)).join("");
      svg.appendChild(sel("path", { d, class: "svg-fit" }));
      vals.forEach((v, i) => {
        const bad = badIdx.has(i) || v < r.lsl || v > r.usl;
        svg.appendChild(sel("circle", { cx: xOf(i), cy: yOf(v), r: bad ? 4.4 : 2.8, class: bad ? "svg-pt outlier" : "svg-pt" }));
      });
      svg.appendChild(sel("text", { x: 4, y: yOf(r.ucl) + 3, class: "svg-cap" }, "UCL"));
      svg.appendChild(sel("text", { x: 4, y: yOf(r.cl) + 3, class: "svg-cap" }, "CL"));
      svg.appendChild(sel("text", { x: 4, y: yOf(r.lcl) + 3, class: "svg-cap" }, "LCL"));
      spcChartBox.appendChild(svg);
    }

    function drawSpcHist(r) {
      spcHistBox.textContent = "";
      spcHistBox.appendChild(el("span", { className: "wb-chart-title", textContent: "Process Distribution vs [LSL, USL] (sturges@1)" }));
      const W = 420, H = 180, pad = 34;
      const svg = sel("svg", { viewBox: `0 0 ${W} ${H}`, class: "lab-svg", role: "img", "aria-label": "SPC process histogram" });
      const h = r.histogram;
      if (!h || !h.edges || !h.counts.length) { spcHistBox.appendChild(svg); return; }
      const lo = Math.min(h.edges[0], r.lsl), hi = Math.max(h.edges[h.edges.length - 1], r.usl);
      const span = Math.max(hi - lo, 1e-9);
      const maxC = Math.max(...h.counts, 1);
      const xOf = (v) => pad + ((v - lo) / span) * (W - 2 * pad);
      const yOf = (c) => H - pad - (c / maxC) * (H - 2 * pad);
      svg.appendChild(sel("rect", { x: xOf(r.lsl), y: pad, width: Math.max(1, xOf(r.usl) - xOf(r.lsl)), height: H - 2 * pad, class: "svg-accept" }));
      for (let i = 0; i < h.counts.length; i++) {
        const x0 = xOf(h.edges[i]), x1 = xOf(h.edges[i + 1]);
        const y = yOf(h.counts[i]);
        svg.appendChild(sel("rect", { x: x0, y, width: Math.max(1, x1 - x0 - 1), height: H - pad - y, class: "svg-bar" }));
      }
      svg.appendChild(sel("text", { x: xOf(r.lsl) - 10, y: H - 10, class: "svg-lbl" }, "LSL"));
      svg.appendChild(sel("text", { x: xOf(r.usl) - 12, y: H - 10, class: "svg-lbl" }, "USL"));
      spcHistBox.appendChild(svg);
    }

    function runSpc() {
      const vals = parseNumericTable(spcTa.value, 1);
      if (vals.length < 5) {
        renderKV(spcKpi, [["Input Error", "Paste at least 5 numeric readings.", "bad"]]);
        return;
      }
      const res = callKernel({
        op: "workbench.spc_analyze",
        params: {
          unit: "mm",
          lsl: Number(lslInp.value),
          usl: Number(uslInp.value),
          rule_set: spcRuleSel.value,
          values: vals,
        },
      });
      if (!res.ok) {
        renderKV(spcKpi, [["SPC Error", res.error, "bad"]]);
        return;
      }
      const r = res.result;
      const fmtIdx = (v) => typeof v === "number" ? fmt(v, 3) : String(v);
      const cpkCls = typeof r.cpk === "number" ? (r.cpk >= 1.33 ? "ok" : r.cpk >= 1.0 ? "warn" : "bad") : "warn";
      renderKV(spcKpi, [
        ["Cp / Cpk (Within MR/d2)", `${fmtIdx(r.cp)} / ${fmtIdx(r.cpk)}`, cpkCls],
        ["Pp / Ppk (Overall)", `${fmtIdx(r.pp)} / ${fmtIdx(r.ppk)}`],
        ["Mean / Std Dev (Within, Overall)", `${fmt(r.mean, 4)} / ${fmt(r.sigma_within, 5)} / ${fmt(r.sigma_overall, 5)} mm`],
        ["Out of Spec", `${r.out_of_spec_count} / ${r.n}`, r.out_of_spec_count === 0 ? "ok" : "bad"],
        ["Run-Rule Flags (" + r.rule_set + ")", `${r.violation_count} (${r.rule_set_review})`, r.violation_count === 0 ? "ok" : "bad"],
      ]);
      drawIChart(r);
      drawSpcHist(r);

      spcViolWrap.textContent = "";
      if (r.violations && r.violations.length) {
        const tb = el("tbody");
        for (const v of r.violations) {
          tb.appendChild(el("tr", {}, [
            el("td", { className: "mono", textContent: `#${v.index + 1}` }),
            el("td", { className: "mono", textContent: v.rule_id }),
            el("td", { className: "mono", textContent: `points #${v.from + 1}..#${v.to + 1}` }),
            el("td", {}, [el("span", { className: "pill spec", textContent: v.review })]),
          ]));
        }
        spcViolWrap.appendChild(el("table", {}, [
          el("thead", {}, [el("tr", {}, [
            el("th", { textContent: "Point" }), el("th", { textContent: "Rule" }),
            el("th", { textContent: "Pattern Span" }), el("th", { textContent: "Review Status" }),
          ])]),
          tb,
        ]));
      }
      spcDigest.textContent = `${r.cap_algorithm_id} \u00b7 d2(n=2)=${fmt(r.d2_n2, 4)} \u00b7 ${res.ms.toFixed(1)} ms \u00b7 ${res.digest}`;
    }

    [lslInp, uslInp, spcRuleSel].forEach((n) => n.addEventListener("change", runSpc));
    renderModeBar();
    renderFeatBar();
    renderSpcBar();
    spcWrap.hidden = true;
    return { run: () => (subMode === "form" ? runForm() : runSpc()), setSubMode };
  }

  // ---------------------------------------------------------------- Tab 4: Result Package Verifier
  function mountVerifyTab(panel, ensureSamplePackage) {
    const fileInput = el("input", { type: "file", accept: ".zip", className: "wb-file-input", "aria-label": "Select Result Package ZIP file" });
    const dropZone = el("div", { className: "wb-drop", tabindex: "0", role: "button", "aria-label": "Drop a Metrology Maven Result Package .zip here or click to choose a file" }, [
      el("strong", { textContent: "Drop any Metrology Maven Result Package (.zip) here — or click to browse" }),
      el("span", { className: "muted", textContent: "100% local in browser RAM via fid-pkg PackageReader. Zero bytes leave your machine." }),
      fileInput,
    ]);
    const actionBar = el("div", { className: "lab-bar" });
    const verdictBox = el("div", { className: "wb-verdict" });
    const kpiWrap = el("div");
    const memberTableWrap = el("div", { className: "tbl" });
    const csvPreviewBox = el("details", {}, [el("summary", { textContent: "Verified results/form3.csv content" })]);
    const csvPre = el("pre", { className: "wb-pre" });
    csvPreviewBox.appendChild(csvPre);

    dropZone.addEventListener("click", (ev) => { if (ev.target !== fileInput) fileInput.click(); });
    dropZone.addEventListener("keydown", (ev) => { if (ev.key === "Enter" || ev.key === " ") { ev.preventDefault(); fileInput.click(); } });
    dropZone.addEventListener("dragover", (ev) => { ev.preventDefault(); dropZone.classList.add("dragover"); });
    dropZone.addEventListener("dragleave", () => dropZone.classList.remove("dragover"));
    dropZone.addEventListener("drop", (ev) => {
      ev.preventDefault();
      dropZone.classList.remove("dragover");
      const file = ev.dataTransfer && ev.dataTransfer.files && ev.dataTransfer.files[0];
      if (file) loadUploadedFile(file);
    });
    fileInput.addEventListener("change", () => {
      const file = fileInput.files && fileInput.files[0];
      if (file) loadUploadedFile(file);
    });

    let uploadSeq = 0;

    async function loadUploadedFile(file) {
      const seq = ++uploadSeq;
      const versionAtStart = sharedState.pkgVersion;
      if (file.size > 700 * 1024) {
        sharedState.setActivePackage(null);
        clearVerifyView(
          "File exceeds the 700 KiB browser WASM buffer cap. Use the native fid CLI for multi-megabyte archives."
        );
        return;
      }
      let buf;
      try {
        buf = new Uint8Array(await file.arrayBuffer());
      } catch (_) {
        if (seq !== uploadSeq || sharedState.pkgVersion !== versionAtStart) return;
        sharedState.setActivePackage(null);
        clearVerifyView("Could not read uploaded .zip file.");
        return;
      }
      if (seq !== uploadSeq || sharedState.pkgVersion !== versionAtStart) return;
      if (buf.byteLength === 0) {
        sharedState.setActivePackage(null);
        clearVerifyView(`Uploaded file ${file.name} is empty (0 bytes).`);
        return;
      }
      sharedState.setActivePackage({ bytes: buf, name: file.name, form3Csv: null, source: "upload" });
      runVerify();
    }

    function simulateTamper() {
      if (!sharedState.originalZipBytes) return;
      const origCsv = sharedState.originalForm3Csv;
      let mutated = null;
      if (origCsv) {
        // Mutate ONE byte in a measured result while keeping valid CSV & valid ZIP CRC-32!
        let nextCsv = origCsv.replace(/(\d+\.\d{2})(\d)(\d mm)/, (_, a, d, b) => a + (d === "9" ? "0" : "9") + b);
        if (nextCsv === origCsv) nextCsv = origCsv.replace(/conforms/i, "tampered");
        let modBytes = encoder.encode(nextCsv);
        if (nextCsv === origCsv) {
          modBytes = encoder.encode(origCsv + " ");
        }
        try {
          mutated = tamperMemberInZip(sharedState.originalZipBytes, "results/form3.csv", modBytes);
        } catch (_err) {
          mutated = null;
        }
      }
      if (!mutated) {
        mutated = sharedState.originalZipBytes.slice();
        const mid = Math.min(mutated.length - 1, Math.max(40, Math.floor(mutated.length / 2)));
        mutated[mid] ^= 0x01;
      }
      sharedState.activeZipBytes = mutated;
      sharedState.isTampered = true;
      sharedState.pkgVersion += 1;
      runVerify();
    }

    function restoreOriginal() {
      if (!sharedState.originalZipBytes) return;
      sharedState.activeZipBytes = sharedState.originalZipBytes.slice();
      sharedState.isTampered = false;
      sharedState.pkgVersion += 1;
      runVerify();
    }

    function renderActionBar() {
      actionBar.textContent = "";
      actionBar.append(
        el("button", {
          type: "button",
          className: "wb-btn",
          textContent: "Load Sample Aerospace Package",
          onclick: () => { ensureSamplePackage(true); runVerify(); },
        }),
        el("button", {
          type: "button",
          className: "wb-btn danger",
          textContent: "Simulate 1-Byte Tamper in Form 3 CSV",
          disabled: !sharedState.originalZipBytes,
          onclick: simulateTamper,
        }),
        el("button", {
          type: "button",
          className: "wb-btn ok",
          textContent: "Restore Original Package",
          disabled: !sharedState.isTampered,
          onclick: restoreOriginal,
        }),
        el("button", {
          type: "button",
          className: "wb-btn",
          textContent: sharedState.isTampered ? "Download Tampered .zip" : "Download Active .zip",
          disabled: !sharedState.activeZipBytes,
          onclick: () => {
            if (!sharedState.activeZipBytes) return;
            const name = sharedState.isTampered ? "TAMPERED-" + sharedState.activeZipName : sharedState.activeZipName;
            triggerDownload(name, sharedState.activeZipBytes, "application/zip");
          },
        })
      );
    }

    let verifiedPkgVersion = -1;

    function clearVerifyView(msg) {
      verifiedPkgVersion = sharedState.pkgVersion;
      verdictBox.className = msg ? "wb-verdict bad" : "wb-verdict";
      verdictBox.textContent = msg || "";
      kpiWrap.textContent = "";
      memberTableWrap.textContent = "";
      csvPre.textContent = "";
      csvPreviewBox.hidden = true;
      renderActionBar();
    }
    sharedState.clearVerifyView = clearVerifyView;

    function runVerify() {
      if (!sharedState.activeZipBytes && !sharedState.inspectFailed) ensureSamplePackage();
      renderActionBar();
      if (!sharedState.activeZipBytes) {
        clearVerifyView(
          "No active package — previous inspection failed. Drop a .zip file or click Load Sample Aerospace Package."
        );
        return;
      }
      verifiedPkgVersion = sharedState.pkgVersion;
      const b64 = bytesToBase64(sharedState.activeZipBytes);
      const res = callKernel({ op: "workbench.verify_package", params: { package_zip_base64: b64 } });
      if (!res.ok) {
        clearVerifyView("Verifier error: " + res.error);
        return;
      }
      const r = res.result;
      if (r.form3_csv_preview && !sharedState.isTampered) {
        sharedState.originalForm3Csv = r.form3_csv_preview;
      }
      const sigCount = Number(r.signature_count || 0);
      const hasSig = sigCount > 0;
      const journalChecked = Boolean(r.journal_checked);
      const journalText = journalChecked
        ? (r.journal_valid ? `${r.journal_entries}-step journal hash chain checked` : `journal hash chain failed`)
        : "no journal present";
      const verdictTone = !r.verified ? "bad" : "warn";
      const integrityHeadline = !r.verified
        ? `PACKAGE REJECTED \u00b7 ${sharedState.isTampered ? "TAMPERED " : ""}${sharedState.activeZipName}`
        : (hasSig
          ? `PACKAGE INTACT \u00b7 SIGNATURE NOT CHECKED HERE \u00b7 ${sharedState.activeZipName}`
          : `PACKAGE INTACT (UNSIGNED) \u00b7 ${sharedState.activeZipName}`);
      const badgeLabel = !r.verified
        ? (r.error_code || "REJECTED")
        : (hasSig ? "INTACT \u00b7 SIG UNCHECKED" : "INTACT \u00b7 UNSIGNED");
      verdictBox.className = "wb-verdict " + verdictTone;
      verdictBox.textContent = "";
      verdictBox.append(
        el("div", {}, [
          el("strong", { textContent: integrityHeadline }),
          el("div", {
            className: "mono",
            textContent: r.verified
              ? (hasSig
                ? `All ${r.member_count} file digests checked (${journalText}), and ${sigCount} DSSE signature(s) present; cryptographic key trust is not checked in this view (use fid-verify --trust-root or Tab 24 DSSE). Checked in ${res.ms.toFixed(1)} ms.`
                : `All ${r.member_count} file digests checked (${journalText}), with 0 cryptographic signatures attached (sender identity not proven; check CSV below for part pass/fail). Checked in ${res.ms.toFixed(1)} ms.`)
              : `Caught ${r.error_code || "pkg.invalid"}: ${r.error_message || "archive failed integrity check"} (${res.ms.toFixed(1)} ms)`,
          }),
        ]),
        el("span", { className: !r.verified ? "pill red" : "pill spec", textContent: badgeLabel })
      );

      const stLabel = r.statement_status === "matched"
        ? `MATCHES MANIFEST (${sigCount} sig${sigCount === 1 ? "" : "s"})`
        : r.statement_status === "absent"
          ? "ABSENT (0 sigs)"
          : "MISMATCH";
      const stClass = r.statement_status === "matched" ? (hasSig ? "warn" : "warn") : r.statement_status === "absent" ? "warn" : "bad";
      const jClass = journalChecked ? (r.journal_valid ? "ok" : "bad") : "warn";
      renderKV(kpiWrap, [
        ["Archive SHA-256", (r.archive_sha256 || "").slice(0, 28) + "\u2026"],
        ["Format / Evidence Tier", `${r.format_version || "\u2014"} \u00b7 ${r.evidence_tier || "\u2014"}`],
        ["Statement & Signatures", stLabel, stClass],
        ["Journal Hash Chain", journalChecked ? (r.journal_note || "\u2014") : "Not present (not checked)", jClass],
      ]);

      const tb = el("tbody");
      for (const m of r.members || []) {
        const ok = m.status === "ok";
        tb.appendChild(el("tr", {}, [
          el("td", { className: "mono", textContent: m.path }),
          el("td", { className: "mono", textContent: m.media_type }),
          el("td", { className: "n", textContent: m.length + " B" }),
          el("td", { className: "mono", textContent: m.sha256.slice(0, 20) + "\u2026" }),
          el("td", {}, [el("span", { className: ok ? "pill ok" : "pill red", textContent: m.status })]),
        ]));
      }
      memberTableWrap.textContent = "";
      memberTableWrap.appendChild(el("table", {}, [
        el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Member Path" }), el("th", { textContent: "Media Type" }),
          el("th", { textContent: "Length" }), el("th", { textContent: "Manifest SHA-256" }),
          el("th", { textContent: "Status" }),
        ])]),
        tb,
      ]));

      csvPreviewBox.hidden = !r.form3_csv_preview;
      if (r.form3_csv_preview) csvPre.textContent = r.form3_csv_preview;
    }

    panel.append(dropZone, actionBar, verdictBox, kpiWrap, memberTableWrap, csvPreviewBox);
    renderActionBar();
    return {
      run: runVerify,
      onShow: () => {
        if (verifiedPkgVersion !== sharedState.pkgVersion) {
          runVerify();
        }
      },
    };
  }

  // ---------------------------------------------------------------- Plugin Tab Registry & Bootstrap
  const pluginTabs = [];
  const platformUxHooks = [];
  let lateMountFn = null;
  let platformUxCtx = null;
  if (typeof window !== "undefined") {
    window.MMWorkbench = {
      registerTab(spec) {
        if (!spec || !spec.id || !spec.label || typeof spec.mount !== "function") return;
        if (pluginTabs.some((t) => t.id === spec.id)) return;
        pluginTabs.push(spec);
        if (typeof lateMountFn === "function") lateMountFn(spec);
      },
      registerPlatformUx(fn) {
        if (typeof fn !== "function") return;
        platformUxHooks.push(fn);
        if (platformUxCtx) {
          try { fn(platformUxCtx); } catch (_) { /* keep platform UX hook fault-isolated */ }
        }
      },
      onKernelCall(fn) {
        if (typeof fn === "function") kernelListeners.push(fn);
      },
      registerCanvasInstance,
      rerenderCanvases,
      el,
      sel,
      callKernel,
      callKernelAsync,
      getRuntimeCaps,
      setGpuStatus,
      renderKV,
      fmt,
      OrbitCanvas,
      triggerDownload,
      bytesToBase64,
      base64ToBytes,
      getThemeColors,
      parseNumericTable,
    };
  }

  async function initWorkbench() {
    const root = document.getElementById("workbench-root");
    if (!root) return;
    const statusPill = document.getElementById("wb-wasm-status");
    const wasmUrl = root.getAttribute("data-wasm-url");
    const expectedSha = root.getAttribute("data-wasm-sha256");
    const workerUrl = root.getAttribute("data-worker-url");

    if (!wasmUrl || !expectedSha || typeof WebAssembly === "undefined") {
      if (statusPill) {
        statusPill.className = "pill spec";
        statusPill.textContent = "WebAssembly unavailable — see local CLI commands below";
      }
      return;
    }

    try {
      const resp = await fetch(wasmUrl);
      if (!resp.ok) throw new Error("HTTP " + resp.status);
      const bytes = await resp.arrayBuffer();
      await verifyWasmDigest(bytes, expectedSha);
      const compiled = await WebAssembly.compile(bytes);
      await topUpWasmPool(compiled, WASM_POOL_TARGET);
      const probe = runKernelWasm(compiled, { op: "canon.digest", params: { json_a: "{\"b\":1,\"a\":2}" } });
      if (probe.exitCode !== 0 || !probe.response || !probe.response.ok) {
        throw new Error((probe.response && probe.response.message) || "WASM self-probe failed");
      }
      wasmModule = compiled;
      wasmSha256 = expectedSha;
      initWasmWorker(workerUrl, compiled);
      if (statusPill) {
        statusPill.className = "pill ok";
        statusPill.textContent = `Local engine ready (${(bytes.byteLength / 1024).toFixed(0)} KB · 0 B uploaded)`;
      }
    } catch (err) {
      if (statusPill) {
        statusPill.className = "pill red";
        statusPill.textContent = "WASM load failed: " + String(err && err.message ? err.message : err);
      }
      return;
    }

    root.textContent = "";
    const tabsMeta = [];
    const catBar = el("div", { className: "wb-cat-bar", role: "group", "aria-label": "Filter workbench tools by metrology discipline" });
    const tabBar = el("div", { className: "wb-tabs", role: "tablist", "aria-label": "Metrology Workbench tools" });
    const panelsHost = el("div", { className: "wb-panels" });
    const panels = {};
    const tabBtns = {};
    const catBtns = {};
    const ctrls = {};
    const ran = {};
    let activeCategory = "all";
    let activeTabId = "inspect";
    let activeHash = "inspect";
    let formSubMode = "form";

    function syncUrlHash(h) {
      if (window.history && typeof window.history.replaceState === "function") {
        const desired = "#" + h;
        if ((window.location.hash || "").toLowerCase() !== desired) {
          try {
            window.history.replaceState(null, "", desired);
          } catch (_) { /* ignore history restrictions */ }
        }
      }
    }

    catBar.appendChild(el("span", { className: "wb-cat-lbl", textContent: "Discipline:" }));
    for (const cat of TAB_CATEGORIES) {
      const cb = el("button", {
        type: "button",
        className: "lab-btn" + (cat.id === activeCategory ? " active" : ""),
        id: "wb-cat-" + cat.id,
        "aria-pressed": cat.id === activeCategory ? "true" : "false",
        textContent: cat.label,
        onclick: () => applyCategory(cat.id, true),
      });
      catBtns[cat.id] = cb;
      catBar.appendChild(cb);
    }

    const cliCode = el("code", { className: "wb-cli-inline", id: "wb-active-cli", textContent: TAB_CLI_SNIPPETS.inspect });
    const copyMsg = el("span", { className: "wb-copy-msg", "aria-live": "polite", textContent: "" });
    let copyTimer = null;
    function flashCopyMsg(msg) {
      copyMsg.textContent = msg;
      if (copyTimer != null) window.clearTimeout(copyTimer);
      copyTimer = window.setTimeout(() => { copyMsg.textContent = ""; }, 2200);
    }
    function copyText(text, okLabel) {
      if (navigator.clipboard && typeof navigator.clipboard.writeText === "function") {
        navigator.clipboard.writeText(text).then(
          () => flashCopyMsg(okLabel),
          () => flashCopyMsg("Clipboard blocked — select text manually")
        );
      } else {
        flashCopyMsg("Clipboard unavailable in this browser context");
      }
    }
    const toolBar = el("div", { className: "wb-tool-bar" }, [
      el("div", { className: "wb-cli-wrap" }, [
        el("span", { className: "wb-cat-lbl", textContent: "CLI:" }),
        cliCode,
      ]),
      el("div", { className: "wb-actions" }, [
        copyMsg,
        el("button", {
          type: "button",
          className: "wb-mini-btn",
          id: "wb-copy-cli",
          textContent: "Copy CLI",
          onclick: () => copyText(cliCode.textContent || "", "Copied CLI command"),
        }),
        el("button", {
          type: "button",
          className: "wb-mini-btn",
          id: "wb-copy-link",
          textContent: "Copy Deep Link",
          onclick: () => {
            try {
              const u = new URL(window.location.href);
              u.hash = "#" + activeHash;
              copyText(u.toString(), "Copied #" + activeHash + " link");
            } catch (_) {
              copyText("#" + activeHash, "Copied #" + activeHash);
            }
          },
        }),
        el("button", {
          type: "button",
          className: "wb-mini-btn",
          id: "wb-print-view",
          textContent: "Print Report View",
          onclick: () => { if (typeof window.print === "function") window.print(); },
        }),
      ]),
    ]);

    const studioHost = el("div", { className: "studio-host", id: "wb-studio-host" });
    const labHost = el("div", { className: "studio-lab-host", id: "wb-lab-host" });
    labHost.hidden = true;
    const labBanner = el("div", { className: "studio-lab-banner" }, [
      el("div", {}, [
        el("strong", { textContent: "All 44 Specialist Metrology & Developer Tools" }),
        el("span", { className: "muted", textContent: " — Deep-linked labs running the exact same local Rust engine." }),
      ]),
      el("button", {
        type: "button",
        className: "studio-ctrl-btn primary",
        id: "wb-back-to-studio",
        textContent: "\u2190 Back to 3D Studio",
        onclick: () => activate("webgpu3d"),
      }),
    ]);

    labHost.append(labBanner, catBar, tabBar, panelsHost, toolBar);
    root.append(studioHost, labHost);

    function refreshCategoryCounts() {
      for (const cat of TAB_CATEGORIES) {
        const count = cat.tabs === null
          ? tabsMeta.length
          : tabsMeta.filter((t) => cat.tabs.includes(t.id)).length;
        catBtns[cat.id].textContent = cat.label + " (" + count + ")";
      }
    }

    function applyCategory(catId, autoSwitch) {
      const cat = TAB_CATEGORIES.find((c) => c.id === catId) || TAB_CATEGORIES[0];
      activeCategory = cat.id;
      for (const c of TAB_CATEGORIES) {
        const on = c.id === activeCategory;
        catBtns[c.id].classList.toggle("active", on);
        catBtns[c.id].setAttribute("aria-pressed", on ? "true" : "false");
      }
      for (const tm of tabsMeta) {
        const show = cat.tabs === null || cat.tabs.includes(tm.id);
        tabBtns[tm.id].hidden = !show;
      }
      if (autoSwitch && tabBtns[activeTabId] && tabBtns[activeTabId].hidden) {
        const firstVisible = tabsMeta.find((t) => !tabBtns[t.id].hidden);
        if (firstVisible) activate(firstVisible.id);
      }
    }

    function addTabDom(tm) {
      if (panels[tm.id]) return panels[tm.id];
      tabsMeta.push(tm);
      const p = el("section", { className: "wb-panel", id: "wb-panel-" + tm.id, role: "tabpanel", "aria-labelledby": "wb-tab-" + tm.id });
      p.hidden = true;
      panels[tm.id] = p;
      const b = el("button", {
        type: "button",
        className: "wb-tab",
        id: "wb-tab-" + tm.id,
        role: "tab",
        tabindex: "-1",
        "aria-selected": "false",
        "aria-controls": "wb-panel-" + tm.id,
        textContent: tm.label,
        onclick: () => activate(tm.id),
      });
      b.addEventListener("keydown", (ev) => {
        const visible = tabsMeta.filter((t) => !tabBtns[t.id].hidden);
        const idx = visible.findIndex((t) => t.id === tm.id);
        if (idx < 0 || !visible.length) return;
        let next = null;
        if (ev.key === "ArrowRight") next = (idx + 1) % visible.length;
        else if (ev.key === "ArrowLeft") next = (idx - 1 + visible.length) % visible.length;
        else if (ev.key === "Home") next = 0;
        else if (ev.key === "End") next = visible.length - 1;
        if (next != null) {
          ev.preventDefault();
          const id = visible[next].id;
          tabBtns[id].focus();
          activate(id);
        }
      });
      tabBtns[tm.id] = b;
      tabBar.appendChild(b);
      if (tm.id === "webgpu3d") {
        studioHost.appendChild(p);
      } else {
        panelsHost.appendChild(p);
      }
      refreshCategoryCounts();
      const cat = TAB_CATEGORIES.find((c) => c.id === activeCategory);
      if (cat && cat.tabs !== null && !cat.tabs.includes(tm.id)) {
        b.hidden = true;
      }
      return p;
    }

    function ensureSamplePackage(forceFresh) {
      if (!sharedState.originalZipBytes || forceFresh) {
        const res = callKernel(
          { op: "workbench.inspect_part", params: { preset: "manifold_pass", include_artifacts: true } },
          { tabId: "verify", source: "verify-sample" }
        );
        if (res.ok && res.result && res.result.package_zip_base64) {
          const r = res.result;
          sharedState.setActivePackage({
            bytes: base64ToBytes(r.package_zip_base64),
            name: `${r.part_number}-${r.serial_number}-package.zip`,
            form3Csv: r.form3_csv,
            source: "sample",
          });
        }
      }
    }

    function onFormSubModeChange(mode, opts) {
      formSubMode = mode === "spc" ? "spc" : "form";
      if (activeTabId === "form") {
        activeHash = formSubMode === "spc" ? "spc" : "form";
        cliCode.textContent = formSubMode === "spc" ? SPC_CLI_SNIPPET : TAB_CLI_SNIPPETS.form;
        if (!opts || opts.syncHash !== false) syncUrlHash(activeHash);
      }
    }

    for (const coreSpec of [
      { id: "inspect", label: "1. Part Inspection & Reports", mount: (p) => mountInspectTab(p, () => activate("verify", true)) },
      { id: "scan", label: "2. 3D Scan-to-CAD + ICP", mount: (p) => mountScanTab(p) },
      { id: "form", label: "3. Form, Fit & SPC", mount: (p) => mountFormSpcTab(p, onFormSubModeChange) },
      { id: "verify", label: "4. Package Verifier", mount: (p) => mountVerifyTab(p, ensureSamplePackage) },
    ]) {
      const p = addTabDom({ id: coreSpec.id, label: coreSpec.label });
      ctrls[coreSpec.id] = coreSpec.mount(p);
    }

    function mountPlugin(pt) {
      if (ctrls[pt.id]) return;
      const p = addTabDom({ id: pt.id, label: pt.label });
      ctrls[pt.id] = pt.mount(p, { activate, sharedState });
    }

    for (const pt of pluginTabs) mountPlugin(pt);
    lateMountFn = (pt) => {
      mountPlugin(pt);
      const curHash = (window.location.hash || "").replace(/^#/, "").toLowerCase();
      if (curHash === pt.id) {
        activate(pt.id, true, { syncHash: false });
      } else if (tabBtns[activeTabId] && tabBtns[activeTabId].hidden && tabBtns[pt.id] && !tabBtns[pt.id].hidden) {
        activate(pt.id, false, { syncHash: false });
      }
    };

    const activateListeners = [];

    function activate(id, forceRun, opts) {
      const options = opts || {};
      const target = tabsMeta.some((t) => t.id === id) ? id : "inspect";
      if (tabBtns[target] && tabBtns[target].hidden) {
        applyCategory("all", false);
      }
      activeTabId = target;
      currentTabIdRef = target;
      activeHash = options.hashOverride || (target === "form" && formSubMode === "spc" ? "spc" : target);
      const inStudio = target === "webgpu3d";
      studioHost.hidden = !inStudio;
      labHost.hidden = inStudio;
      for (const tm of tabsMeta) {
        const on = tm.id === target;
        panels[tm.id].hidden = !on;
        tabBtns[tm.id].setAttribute("aria-selected", on ? "true" : "false");
        tabBtns[tm.id].setAttribute("tabindex", on ? "0" : "-1");
      }
      cliCode.textContent = activeHash === "spc" ? SPC_CLI_SNIPPET : (TAB_CLI_SNIPPETS[target] || TAB_CLI_SNIPPETS.inspect);
      if (options.syncHash !== false) {
        syncUrlHash(activeHash);
      }
      for (const fn of activateListeners) {
        try { fn(target, activeHash); } catch (_) { /* keep tab activation fault-isolated */ }
      }
      const ctrl = ctrls[target];
      if (!ctrl) return;
      if (!ran[target] || forceRun) {
        ran[target] = true;
        if (typeof ctrl.run === "function") ctrl.run();
      } else {
        if (typeof ctrl.onShow === "function") ctrl.onShow();
        if (typeof ctrl.renderCanvas === "function") ctrl.renderCanvas();
      }
    }

    platformUxCtx = {
      root,
      studioHost,
      labHost,
      catBar,
      tabBar,
      panelsHost,
      toolBar,
      getTabsMeta: () => tabsMeta.slice(),
      getCategories: () => TAB_CATEGORIES.slice(),
      getCliSnippet: (id) => (id === "spc" ? SPC_CLI_SNIPPET : (TAB_CLI_SNIPPETS[id] || "")),
      getActiveTabId: () => activeTabId,
      getActiveHash: () => activeHash,
      activate,
      openLab: (id) => activate(id && id !== "webgpu3d" ? id : "inspect"),
      applyCategory,
      rerenderCanvases,
      onActivate: (fn) => { if (typeof fn === "function") activateListeners.push(fn); },
    };
    window.MMWorkbench.activate = activate;
    window.MMWorkbench.openLab = (id) => activate(id && id !== "webgpu3d" ? id : "inspect");
    window.MMWorkbench.copyText = copyText;
    window.MMWorkbench.TAB_CLI_SNIPPETS = TAB_CLI_SNIPPETS;
    for (const hook of platformUxHooks) {
      try { hook(platformUxCtx); } catch (_) { /* keep platform UX hook fault-isolated */ }
    }

    window.addEventListener("hashchange", () => {
      const h = (window.location.hash || "").replace(/^#/, "").toLowerCase();
      if (h === "studio" || h === "" || h === "webgpu3d") {
        if (activeTabId !== "webgpu3d" && tabsMeta.some((t) => t.id === "webgpu3d")) {
          activate("webgpu3d", false, { syncHash: false });
        }
      } else if (h === "spc") {
        ran.form = true;
        activate("form", false, { syncHash: false, hashOverride: "spc" });
        if (ctrls.form && typeof ctrls.form.setSubMode === "function") ctrls.form.setSubMode("spc", { syncHash: false });
      } else if (h === "form") {
        ran.form = true;
        activate("form", false, { syncHash: false, hashOverride: "form" });
        if (ctrls.form && typeof ctrls.form.setSubMode === "function") ctrls.form.setSubMode("form", { syncHash: false });
      } else if (tabsMeta.some((t) => t.id === h) && h !== activeTabId) {
        activate(h, false, { syncHash: false });
      }
    });

    const hash = (window.location.hash || "").replace(/^#/, "").toLowerCase();
    if (hash === "spc") {
      ran.form = true;
      activate("form", false, { syncHash: false, hashOverride: "spc" });
      ctrls.form.setSubMode("spc", { syncHash: false });
    } else if (hash === "studio") {
      const defaultTab = tabsMeta.some((t) => t.id === "webgpu3d") ? "webgpu3d" : "inspect";
      activate(defaultTab, true, { syncHash: false });
    } else if (tabsMeta.some((t) => t.id === hash)) {
      activate(hash, true, { syncHash: false });
    } else {
      const defaultTab = tabsMeta.some((t) => t.id === "webgpu3d") ? "webgpu3d" : "inspect";
      activate(defaultTab, true, { syncHash: false });
    }
  }

  if (typeof document !== "undefined") {
    // Wait for DOMContentLoaded (which fires strictly after all <script defer> plugin modules execute).
    if (document.readyState === "complete") {
      initWorkbench();
    } else {
      document.addEventListener("DOMContentLoaded", initWorkbench, { once: true });
    }
  }
})();
