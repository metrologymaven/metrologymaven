/* Metrology Maven Live Workbench — Wave 7 Trust, Cryptography & Governance Plugin
 * Registers Tabs 24–28:
 *   24. #dsse    — DSSE v1.0 Cryptographic Signature & Tamper Verifier (fid-sign-core)
 *   25. #chain   — Tamper-Evident Journal Hash-Chain Auditor (fid-chain + fid-trust-canon)
 *   26. #profile — Regulated Governance Profile Explorer (fid-profile)
 *   27. #uuid    — Deterministic RFC 9562 UUIDv5 & QIF QPId Generator (fid-uuid)
 *   28. #vocab   — Clean-Room Metrology Claim & Vocabulary Auditor (fid-vocab)
 * Zero third-party origins; strict style-src 'self' (DOM createElement only, zero inline styles).
 */
(function () {
  "use strict";
  if (typeof window === "undefined" || !window.MMWorkbench) return;
  const { registerTab, el, sel, callKernel, renderKV, fmt } = window.MMWorkbench;

  function setActiveButton(map, activeKey) {
    for (const [k, btn] of Object.entries(map)) {
      const on = k === activeKey;
      btn.classList.toggle("active", on);
      btn.setAttribute("aria-pressed", on ? "true" : "false");
    }
  }

  // ---------------------------------------------------------------- Tab 24: DSSE v1.0 Signature Verifier
  function mountDsseTab(panel) {
    const st = { preset: "ed25519_valid", customEnv: "", customPem: "", tamperPayload: false, tamperSig: false };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const sigTableWrap = el("div", { className: "tbl" });
    const payloadPre = el("pre", { className: "wb-pre" });
    const envTa = el("textarea", { id: "wb-dsse-env", className: "lab-ta mono", rows: "6", "aria-label": "DSSE v1.0 Envelope JSON" });
    const pemTa = el("textarea", { id: "wb-dsse-pem", className: "lab-ta mono", rows: "4", "aria-label": "SPKI Public Key PEM" });
    const chkPayload = el("input", { id: "wb-dsse-tp", type: "checkbox" });
    const chkSig = el("input", { id: "wb-dsse-ts", type: "checkbox" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "ed25519_valid", label: "Ed25519 (Valid)" },
      { id: "p256_valid", label: "ECDSA P-256 (Valid)" },
      { id: "dual_signed_ed25519", label: "Dual-Signed (Ed25519 Key)" },
      { id: "dual_signed_p256", label: "Dual-Signed (P-256 Key)" },
      { id: "p256_high_s", label: "Attack: High-S Malleability" },
      { id: "p256_noncanonical_der", label: "Attack: Non-Canonical DER" },
      { id: "rsa_unsupported", label: "Refusal: Unsupported RSA" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => {
          st.preset = p.id;
          st.customEnv = "";
          st.customPem = "";
          st.tamperPayload = false;
          st.tamperSig = false;
          chkPayload.checked = false;
          chkSig.checked = false;
          run(true);
        },
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    chkPayload.addEventListener("change", () => { st.tamperPayload = chkPayload.checked; run(false); });
    chkSig.addEventListener("change", () => { st.tamperSig = chkSig.checked; run(false); });

    const verifyCustomBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Verify Custom DSSE + PEM",
      onclick: () => {
        st.customEnv = envTa.value;
        st.customPem = pemTa.value;
        run(false);
      },
    });

    function run(syncText) {
      setActiveButton(presetBtns, st.customEnv || st.customPem ? "" : st.preset);
      const req = { preset: st.preset, tamper_payload: st.tamperPayload, tamper_sig: st.tamperSig };
      if (st.customEnv) req.envelope_json = st.customEnv;
      if (st.customPem) req.public_key_pem = st.customPem;
      const out = callKernel({ op: "workbench.dsse_verify", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "DSSE verification error";
        return;
      }
      const r = out.result;
      if (syncText) {
        envTa.value = r.envelope_json || "";
        pemTa.value = r.public_key_pem || "";
      }

      const ok = r.status === "verified";
      verdictBox.className = "wb-verdict " + (ok ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", {
        textContent: ok
          ? ("SIGNATURE VERIFIED · " + r.key_algorithm)
          : ("SIGNATURE REFUSED · " + (r.error_code || "sig.invalid")),
      }));
      verdictBox.appendChild(el("span", {
        className: "mono",
        textContent: (r.signature_count || 0) + " sig(s) · PAE " + (r.pae_bytes_len || 0) + " B (" + fmt(out.ms, 1) + " ms)",
      }));

      renderKV(kvWrap, [
        ["Key Algorithm", r.key_algorithm || "—", ok ? "ok" : "bad"],
        ["SPKI Key Fingerprint", r.key_fingerprint ? r.key_fingerprint.slice(0, 24) + "\u2026" : "Refused", ""],
        ["Payload Type", r.payload_type || "—", ""],
        ["PAE SHA-256", r.pae_sha256 ? r.pae_sha256.slice(0, 31) + "\u2026" : "—", ""],
        ["Refusal Reason", ok ? "None (strict cryptographic verification passed)" : (r.error_message || r.error_code || "Refused"), ok ? "ok" : "bad"],
      ]);

      sigTableWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "#" }),
        el("th", { textContent: "Envelope Key ID (SHA-256 SPKI)" }),
        el("th", { textContent: "Signature Bytes" }),
        el("th", { textContent: "Matches Public Key" }),
      ])]));
      const tb = el("tbody");
      (r.signatures || []).forEach((s, i) => {
        const isWild = !s.keyid && s.keyid_matches_key;
        const lbl = isWild ? "WILDCARD" : s.keyid_matches_key ? "MATCH" : "OTHER KEY";
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: String(i + 1) }),
          el("td", { className: "mono", textContent: s.keyid || "(wildcard)" }),
          el("td", { className: "n", textContent: String(s.sig_bytes || 0) + " B" }),
          el("td", {}, [el("span", { className: s.keyid_matches_key ? "pill ok" : "pill spec", textContent: lbl })]),
        ]));
      });
      tbl.appendChild(tb);
      sigTableWrap.appendChild(tbl);

      payloadPre.textContent = "Decoded DSSE payload (" + (r.payload_bytes_len || 0) + " bytes):\n" + (r.payload_preview || "");
      digestP.textContent = "Verifier crate: fid-sign-core (DSSE v1.0 PAE + Ed25519/P-256 strict) · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "lab-bar" }, [
        el("label", { className: "lab-check", for: "wb-dsse-tp" }, [chkPayload, el("span", { textContent: "Flip 1 bit in decoded payload (tamper test)" })]),
        el("label", { className: "lab-check", for: "wb-dsse-ts" }, [chkSig, el("span", { textContent: "Flip 1 bit in signature bytes (tamper test)" })]),
      ]),
      el("label", { for: "wb-dsse-env", className: "mono", textContent: "DSSE v1.0 Envelope JSON (editable):" }),
      envTa,
      el("label", { for: "wb-dsse-pem", className: "mono", textContent: "SubjectPublicKeyInfo Public Key PEM (Ed25519 or ECDSA P-256):" }),
      pemTa,
      el("div", { className: "wb-actions" }, [verifyCustomBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Verify real DSSE v1.0 cryptographic attestations using "),
      el("code", { textContent: "fid-sign-core" }),
      document.createTextNode(" (strict Ed25519 and low-S canonical DER ECDSA P-256). Test high-S malleability rejection, unsupported key refusal, or live 1-bit tampering in browser RAM."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, kvWrap, sigTableWrap, payloadPre, digestP);
    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 25: Journal Hash-Chain Auditor
  function mountChainTab(panel) {
    const st = { attack: "clean", targetIndex: 4, customJsonl: "" };
    const attackBar = el("div", { className: "lab-bar" });
    const attackBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const svgBox = el("div", { className: "lab-canvas" });
    const kvWrap = el("div");
    const findingsWrap = el("div", { className: "tbl" });
    const entriesWrap = el("div", { className: "tbl" });
    const jsonlTa = el("textarea", { id: "wb-chn-ta", className: "lab-ta mono", rows: "6", "aria-label": "journal/segment.jsonl lines" });
    const targetSel = el("select", { id: "wb-chn-idx", className: "lab-select" });
    for (let i = 1; i <= 6; i++) {
      targetSel.appendChild(el("option", { value: String(i), textContent: "Entry index " + i + " (seq " + (i + 1) + ")" }));
    }
    targetSel.value = "4";
    targetSel.addEventListener("change", () => {
      st.targetIndex = Number(targetSel.value);
      st.customJsonl = "";
      run(true);
    });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const a of [
      { id: "clean", label: "Intact 8-Entry Chain" },
      { id: "modify_entry", label: "Attack: Modify Header" },
      { id: "remove_entry", label: "Attack: Delete Entry" },
      { id: "insert_repeat_seq", label: "Attack: Repeat Seq" },
      { id: "reorder_entries", label: "Attack: Swap Entries" },
      { id: "truncate_json", label: "Attack: Truncate JSON" },
      { id: "unanchored_slice", label: "Attack: Unanchored Slice" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: a.label,
        onclick: () => {
          st.attack = a.id;
          st.customJsonl = "";
          run(true);
        },
      });
      attackBtns[a.id] = b;
      attackBar.appendChild(b);
    }

    const walkCustomBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Walk Custom segment.jsonl",
      onclick: () => {
        st.customJsonl = jsonlTa.value;
        run(false);
      },
    });

    function drawChainSvg(entries) {
      svgBox.textContent = "";
      const list = (entries || []).slice(0, 10);
      const H = 108, bw = 72, bh = 50, gap = 14;
      const startX = 12, y = 28;
      const W = Math.max(720, startX * 2 + list.length * bw + Math.max(0, list.length - 1) * gap);
      const svg = sel("svg", { class: "lab-svg", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Journal hash-chain link diagram" });
      svg.appendChild(sel("text", { class: "svg-cap", x: "12", y: "16" }, "Independent RFC 8785 (fid-trust-canon) hash-chain walk — green: verified, red: first failing link"));
      list.forEach((ent, i) => {
        const x = startX + i * (bw + gap);
        const cls = ent.status === "VERIFIED" ? "svg-accept" : ent.status === "BROKEN" ? "svg-hull" : "svg-zone";
        svg.appendChild(sel("rect", { class: cls, x: String(x), y: String(y), width: String(bw), height: String(bh), rx: "4" }));
        svg.appendChild(sel("text", { class: "svg-lbl", x: String(x + 6), y: String(y + 18) }, "seq " + (ent.seq == null ? "?" : String(ent.seq))));
        svg.appendChild(sel("text", { class: "svg-cap", x: String(x + 6), y: String(y + 34) }, (ent.command_id || "").slice(0, 10)));
        svg.appendChild(sel("text", { class: "svg-cap", x: String(x + 6), y: String(y + 46) }, ent.status));
        if (i + 1 < list.length) {
          const x1 = x + bw, x2 = x + bw + gap, ym = y + bh / 2;
          const nextSt = list[i + 1].status;
          const linkCls = nextSt === "BROKEN" ? "svg-bad" : (ent.status === "VERIFIED" && nextSt === "VERIFIED" ? "svg-clean" : "svg-dash");
          svg.appendChild(sel("line", { class: linkCls, x1: String(x1), y1: String(ym), x2: String(x2), y2: String(ym) }));
        }
      });
      svgBox.appendChild(svg);
    }

    function run(syncText) {
      setActiveButton(attackBtns, st.customJsonl ? "" : st.attack);
      const req = st.customJsonl ? { segment_jsonl: st.customJsonl } : { attack: st.attack, target_index: st.targetIndex };
      const out = callKernel({ op: "workbench.chain_audit", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Chain walk failed";
        return;
      }
      const r = out.result;
      if (syncText && r.segment_jsonl) jsonlTa.value = r.segment_jsonl;

      verdictBox.className = "wb-verdict " + (r.is_valid ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", {
        textContent: r.verdict + " · " + r.entries_verified + "/" + r.entries_total + " entries verified",
      }));
      verdictBox.appendChild(el("span", {
        className: "mono",
        textContent: r.first_failing_index == null ? "0 breaks (" + fmt(out.ms, 1) + " ms)" : ("Break at index " + r.first_failing_index + " (" + fmt(out.ms, 1) + " ms)"),
      }));

      drawChainSvg(r.entries);
      renderKV(kvWrap, [
        ["Scenario", r.description || "", r.is_valid ? "ok" : "bad"],
        ["Findings", String((r.findings || []).length), (r.findings || []).length ? "bad" : "ok"],
        ["Segment SHA-256", (r.segment_sha256 || "").slice(0, 31) + "\u2026", ""],
      ]);

      findingsWrap.textContent = "";
      if (r.findings && r.findings.length) {
        const ft = el("table");
        ft.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Entry Index" }),
          el("th", { textContent: "Finding Kind" }),
          el("th", { textContent: "Detail" }),
        ])]));
        const fb = el("tbody");
        for (const f of r.findings) {
          fb.appendChild(el("tr", {}, [
            el("td", { className: "n", textContent: String(f.index) }),
            el("td", {}, [el("span", { className: "pill red", textContent: f.kind })]),
            el("td", { className: "mono", textContent: f.detail }),
          ]));
        }
        ft.appendChild(fb);
        findingsWrap.appendChild(ft);
      }

      entriesWrap.textContent = "";
      const et = el("table");
      et.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Idx" }),
        el("th", { textContent: "Seq" }),
        el("th", { textContent: "Command / Kind" }),
        el("th", { textContent: "Prev Hash" }),
        el("th", { textContent: "Entry Hash" }),
        el("th", { textContent: "Status" }),
      ])]));
      const eb = el("tbody");
      for (const e of r.entries || []) {
        const pcls = e.status === "VERIFIED" ? "pill ok" : e.status === "BROKEN" ? "pill red" : "pill spec";
        eb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: String(e.index) }),
          el("td", { className: "n", textContent: e.seq == null ? "—" : String(e.seq) }),
          el("td", { className: "mono", textContent: e.command_id }),
          el("td", { className: "mono", textContent: e.prev_short + "\u2026" }),
          el("td", { className: "mono", textContent: e.hash_short + "\u2026" }),
          el("td", {}, [el("span", { className: pcls, textContent: e.status })]),
        ]));
      }
      et.appendChild(eb);
      entriesWrap.appendChild(et);
      digestP.textContent = "Verifier crates: fid-chain::walk_segment_bytes + fid-trust-canon · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-field" }, [
        el("label", { for: "wb-chn-idx", textContent: "Target Entry Index for Tamper Injection" }),
        targetSel,
      ]),
      el("label", { for: "wb-chn-ta", className: "mono", textContent: "Raw journal/segment.jsonl (editable):" }),
      jsonlTa,
      el("div", { className: "wb-actions" }, [walkCustomBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Walk a "),
      el("code", { textContent: "journal/segment.jsonl" }),
      document.createTextNode(" stream using "),
      el("code", { textContent: "fid-chain" }),
      document.createTextNode(" and the independent RFC 8785 canonicalizer "),
      el("code", { textContent: "fid-trust-canon" }),
      document.createTextNode(". Inject header edits, deletions, sequence repeats, swaps, truncations, or unanchored slices to watch fail-closed chain detection."),
    ]));
    panel.append(attackBar, controlsBox, verdictBox, svgBox, kvWrap, findingsWrap, entriesWrap, digestP);
    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 26: Governance Profile Explorer
  function mountProfileTab(panel) {
    const st = { profile: "regulated", tenantPreset: "none", customTenant: "" };
    const profBar = el("div", { className: "lab-bar" });
    const profBtns = {};
    const tenBar = el("div", { className: "lab-bar" });
    const tenBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const cmpWrap = el("div", { className: "tbl" });
    const tenTa = el("textarea", { id: "wb-prof-ta", className: "lab-ta mono", rows: "4", "aria-label": "Tenant parameter JSON override" });
    const canonPre = el("pre", { className: "wb-pre" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "lean", label: "Lean (Shop-Floor)" },
      { id: "regulated", label: "Regulated (Aerospace / Medical)" },
      { id: "assistive_only", label: "Assistive-Only (Human Commits)" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => {
          st.profile = p.id;
          st.customTenant = "";
          run(true);
        },
      });
      profBtns[p.id] = b;
      profBar.appendChild(b);
    }

    for (const t of [
      { id: "none", label: "Built-In Defaults" },
      { id: "two_stage_qa", label: "Tenant: 2-Stage QA + X_FAIR_QA" },
      { id: "forbidden_override", label: "Refusal: Override Software Keys" },
      { id: "missing_approved", label: "Refusal: Drop APPROVED Meaning" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: t.label,
        onclick: () => {
          st.tenantPreset = t.id;
          st.customTenant = "";
          run(true);
        },
      });
      tenBtns[t.id] = b;
      tenBar.appendChild(b);
    }

    const applyTenantBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Instantiate with Custom Tenant JSON",
      onclick: () => {
        st.customTenant = tenTa.value;
        run(false);
      },
    });

    function run(syncText) {
      setActiveButton(profBtns, st.profile);
      setActiveButton(tenBtns, st.customTenant ? "" : st.tenantPreset);
      const req = { profile: st.profile, tenant_preset: st.tenantPreset };
      if (st.customTenant) req.tenant_json = st.customTenant;
      const out = callKernel({ op: "workbench.profile_inspect", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Profile error";
        return;
      }
      const r = out.result;
      if (syncText) tenTa.value = r.tenant_json || "{}";

      const ok = r.status === "instantiated";
      verdictBox.className = "wb-verdict " + (ok ? "ok" : "bad");
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", {
        textContent: ok
          ? ("PROFILE INSTANTIATED · " + r.selected_profile)
          : ("TENANT OVERRIDE REFUSED · " + (r.error_code || "profile.error")),
      }));
      verdictBox.appendChild(el("span", {
        className: "mono",
        textContent: ok ? ((r.canonical_digest || "").slice(0, 27) + "\u2026 (" + fmt(out.ms, 1) + " ms)") : (r.error_message || ""),
      }));

      cmpWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "Built-In Profile" }),
        el("th", { textContent: "Agent Writes" }),
        el("th", { textContent: "Software Keys" }),
        el("th", { textContent: "Release Signatures" }),
        el("th", { textContent: "Dual-Person Program Release" }),
        el("th", { textContent: "Required Meanings" }),
        el("th", { textContent: "Canonical Digest" }),
      ])]));
      const tb = el("tbody");
      for (const p of r.all_profiles || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { className: "mono", textContent: p.name + (p.name === r.selected_profile ? " *" : "") }),
          el("td", { className: "mono", textContent: p.agent_writes }),
          el("td", { className: "mono", textContent: p.allow_software_keys ? "allowed" : "hardware-only" }),
          el("td", { className: "mono", textContent: p.release_requires_signatures ? "required" : "optional" }),
          el("td", { className: "mono", textContent: p.program_release_by_other }),
          el("td", { className: "mono", textContent: (p.required_meanings || []).join(" → ") || "none" }),
          el("td", { className: "mono", textContent: (p.digest || "").slice(0, 19) + "\u2026" }),
        ]));
      }
      tbl.appendChild(tb);
      cmpWrap.appendChild(tbl);

      canonPre.textContent = ok
        ? ("Member path: " + r.member_path + "\nSHA-256: " + r.canonical_digest + "\n\n" + r.canonical_json)
        : ("Fail-closed refusal from fid_profile::instantiate:\nCode: " + r.error_code + "\nDetail: " + r.error_message);
      digestP.textContent = "Governance crate: fid-profile (TRUST.PROFILE.DEFS) · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      tenBar,
      el("label", { for: "wb-prof-ta", className: "mono", textContent: "Tenant parameter JSON (allowed keys: required_meanings on regulated, tenant_meanings X_*):" }),
      tenTa,
      el("div", { className: "wb-actions" }, [applyTenantBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Inspect Metrology Maven's three built-in governance profiles via "),
      el("code", { textContent: "fid-profile" }),
      document.createTextNode(" and verify that forbidden tenant overrides (such as weakening hardware-key or APPROVED signature rules) fail closed."),
    ]));
    panel.append(profBar, controlsBox, verdictBox, cmpWrap, canonPre, digestP);
    return { run: () => run(true) };
  }

  // ---------------------------------------------------------------- Tab 27: RFC 9562 UUIDv5 & QIF QPId Generator
  function mountUuidTab(panel) {
    const st = {
      namespace: "qif_project",
      partNumber: "MM-AERO-401",
      revision: "Rev-C",
      featuresCsv: "Datum_A_Plane, Datum_B_Bore, Datum_C_Slot, Main_Bore_Dia, Main_Bore_Position, Flange_Flatness",
      inspectUuid: "6ba7b810-9dad-11d1-80b4-00c04fd430c8",
    };
    const nsBar = el("div", { className: "lab-bar" });
    const nsBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const tableWrap = el("div", { className: "tbl" });
    const pnInp = el("input", { id: "wb-uid-pn", type: "text", value: st.partNumber });
    const revInp = el("input", { id: "wb-uid-rev", type: "text", value: st.revision });
    const inspInp = el("input", { id: "wb-uid-chk", type: "text", value: st.inspectUuid });
    const featTa = el("textarea", { id: "wb-uid-feat", className: "lab-ta mono", rows: "3", "aria-label": "Feature names for deterministic QIF QPId derivation" });
    featTa.value = st.featuresCsv;
    const digestP = el("p", { className: "lab-digest mono" });

    for (const ns of [
      { id: "qif_project", label: "QIF Project Namespace" },
      { id: "dns", label: "RFC 9562 DNS" },
      { id: "url", label: "RFC 9562 URL" },
      { id: "oid", label: "RFC 9562 OID" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: ns.label,
        onclick: () => { st.namespace = ns.id; run(); },
      });
      nsBtns[ns.id] = b;
      nsBar.appendChild(b);
    }

    const deriveBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Derive Deterministic QPIds",
      onclick: () => {
        st.partNumber = pnInp.value;
        st.revision = revInp.value;
        st.featuresCsv = featTa.value;
        st.inspectUuid = inspInp.value;
        run();
      },
    });

    function run() {
      setActiveButton(nsBtns, st.namespace);
      const out = callKernel({
        op: "workbench.uuid_derive",
        params: {
          namespace: st.namespace,
          part_number: st.partNumber,
          revision: st.revision,
          features_csv: st.featuresCsv,
          inspect_uuid: st.inspectUuid,
        },
      });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "UUID derivation error";
        return;
      }
      const r = out.result;
      verdictBox.className = "wb-verdict ok";
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", { textContent: "DOCUMENT QPID: " + r.document_qpid }));
      verdictBox.appendChild(el("span", { className: "mono", textContent: "UUIDv" + r.document_version + " · " + r.feature_count + " derived features (" + fmt(out.ms, 1) + " ms)" }));

      const insp = r.inspected;
      const inspStatus = !insp ? "None provided" : insp.valid
        ? ("Valid (v" + insp.version + ", variant 0b" + insp.variant_bits.toString(2).padStart(2, "0") + ")")
        : ("Invalid (" + insp.error_code + ")");

      renderKV(kvWrap, [
        ["Namespace", r.namespace_label, ""],
        ["Namespace UUID", r.namespace_uuid, ""],
        ["Canonical Document Key", r.document_key, ""],
        ["Inspected UUID Audit", inspStatus, insp ? (insp.valid ? "ok" : "bad") : ""],
      ]);

      tableWrap.textContent = "";
      const tbl = el("table");
      tbl.appendChild(el("thead", {}, [el("tr", {}, [
        el("th", { textContent: "#" }),
        el("th", { textContent: "Feature" }),
        el("th", { textContent: "Canonical Key" }),
        el("th", { textContent: "Derived RFC 9562 UUIDv5 (QPId)" }),
      ])]));
      const tb = el("tbody");
      for (const row of r.derived || []) {
        tb.appendChild(el("tr", {}, [
          el("td", { className: "n", textContent: String(row.index) }),
          el("td", { textContent: row.feature }),
          el("td", { className: "mono", textContent: row.canonical_name }),
          el("td", { className: "mono", textContent: row.qpid }),
        ]));
      }
      tbl.appendChild(tb);
      tableWrap.appendChild(tbl);
      digestP.textContent = "Identity crate: fid-uuid (RFC 9562 UUIDv5) · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("div", { className: "wb-slider-grid" }, [
        el("div", { className: "wb-field" }, [el("label", { for: "wb-uid-pn", textContent: "Part Number" }), pnInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-uid-rev", textContent: "Revision" }), revInp]),
        el("div", { className: "wb-field" }, [el("label", { for: "wb-uid-chk", textContent: "Inspect / Parse Existing UUID" }), inspInp]),
      ]),
      el("label", { for: "wb-uid-feat", className: "mono", textContent: "Feature Names (comma or newline separated, up to 32):" }),
      featTa,
      el("div", { className: "wb-actions" }, [deriveBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Derive deterministic RFC 9562 UUIDv5 identifiers (QIF 3.0 QPIds) from canonical part and feature names using "),
      el("code", { textContent: "fid-uuid" }),
      document.createTextNode(", ensuring reproducible persistent IDs across machines and CAD revisions."),
    ]));
    panel.append(nsBar, controlsBox, verdictBox, kvWrap, tableWrap, digestP);
    return { run };
  }

  // ---------------------------------------------------------------- Tab 28: Metrology Claim & Vocabulary Auditor
  function mountVocabTab(panel) {
    const st = { preset: "mixed_audit", customText: "" };
    const presetBar = el("div", { className: "lab-bar" });
    const presetBtns = {};
    const verdictBox = el("div", { className: "wb-verdict", "aria-live": "polite" });
    const kvWrap = el("div");
    const findingsWrap = el("div", { className: "tbl" });
    const textTa = el("textarea", { id: "wb-voc-ta", className: "lab-ta mono", rows: "6", "aria-label": "Metrology report or SOP prose to audit" });
    const digestP = el("p", { className: "lab-digest mono" });

    for (const p of [
      { id: "clean_fai_report", label: "Clean FAI Copy (PASS)" },
      { id: "unqualified_claims", label: "Unqualified Claim Words (FAIL)" },
      { id: "terminology_drift", label: "Terminology Drift (WARN)" },
      { id: "mixed_audit", label: "Mixed SOP Audit" },
    ]) {
      const b = el("button", {
        type: "button",
        className: "lab-btn",
        "aria-pressed": "false",
        textContent: p.label,
        onclick: () => {
          st.preset = p.id;
          st.customText = "";
          run(true);
        },
      });
      presetBtns[p.id] = b;
      presetBar.appendChild(b);
    }

    const lintBtn = el("button", {
      type: "button",
      className: "wb-btn primary",
      textContent: "Audit Text with fid-vocab",
      onclick: () => {
        st.customText = textTa.value;
        run(false);
      },
    });

    function run(syncText) {
      setActiveButton(presetBtns, st.customText ? "" : st.preset);
      const req = st.customText ? { text: st.customText } : { preset: st.preset };
      const out = callKernel({ op: "workbench.vocab_lint", params: req });
      if (!out.ok) {
        verdictBox.className = "wb-verdict bad";
        verdictBox.textContent = out.error || "Vocab lint error";
        return;
      }
      const r = out.result;
      if (syncText && r.text) textTa.value = r.text;

      const cls = r.verdict === "PASS" ? "ok" : r.verdict === "WARN" ? "warn" : "bad";
      verdictBox.className = "wb-verdict " + cls;
      verdictBox.textContent = "";
      verdictBox.appendChild(el("strong", {
        textContent: r.verdict + " · " + r.error_count + " error(s), " + r.warning_count + " warning(s)",
      }));
      verdictBox.appendChild(el("span", {
        className: "mono",
        textContent: r.units_checked + " line(s) · " + r.rules_count + " rules (" + fmt(out.ms, 1) + " ms)",
      }));

      renderKV(kvWrap, [
        ["Ruleset Version", r.rules_version || "", ""],
        ["Summary", r.note || "", cls],
        ["Input SHA-256", (r.text_sha256 || "").slice(0, 31) + "\u2026", ""],
      ]);

      findingsWrap.textContent = "";
      if (r.findings && r.findings.length) {
        const tbl = el("table");
        tbl.appendChild(el("thead", {}, [el("tr", {}, [
          el("th", { textContent: "Line" }),
          el("th", { textContent: "Rule" }),
          el("th", { textContent: "Severity" }),
          el("th", { textContent: "Matched" }),
          el("th", { textContent: "Guidance" }),
        ])]));
        const tb = el("tbody");
        for (const f of r.findings) {
          const pcls = f.severity === "error" ? "pill red" : "pill spec";
          tb.appendChild(el("tr", {}, [
            el("td", { className: "n", textContent: String(f.line) }),
            el("td", { className: "mono", textContent: f.rule }),
            el("td", {}, [el("span", { className: pcls, textContent: f.severity.toUpperCase() })]),
            el("td", { className: "mono", textContent: (f.matched || []).join(", ") }),
            el("td", { textContent: f.message }),
          ]));
        }
        tbl.appendChild(tb);
        findingsWrap.appendChild(tbl);
      } else {
        findingsWrap.appendChild(el("p", { className: "muted", textContent: "Zero findings — all claims carry explicit standard designators and preferred metrology wording." }));
      }
      digestP.textContent = "Lint crate: fid-vocab (fid-vocab-rules/1) · Canonical D0 digest: " + out.digest;
    }

    const controlsBox = el("div", { className: "wb-controls-box" }, [
      el("label", { for: "wb-voc-ta", className: "mono", textContent: "Inspection report notes or quality copy (editable):" }),
      textTa,
      el("div", { className: "wb-actions" }, [lintBtn]),
    ]);

    panel.appendChild(el("p", { className: "muted" }, [
      document.createTextNode("Audit metrology reports, SOPs and release notes in-browser with "),
      el("code", { textContent: "fid-vocab" }),
      document.createTextNode(" to catch unqualified regulated claim language (VC001) and non-preferred terminology (VC004/VC005)."),
    ]));
    panel.append(presetBar, controlsBox, verdictBox, kvWrap, findingsWrap, digestP);
    return { run: () => run(true) };
  }

  registerTab({ id: "dsse", label: "24. DSSE v1.0 Signatures", mount: mountDsseTab });
  registerTab({ id: "chain", label: "25. Journal Hash-Chain", mount: mountChainTab });
  registerTab({ id: "profile", label: "26. Governance Profiles", mount: mountProfileTab });
  registerTab({ id: "uuid", label: "27. QIF UUIDv5 / QPId", mount: mountUuidTab });
  registerTab({ id: "vocab", label: "28. Claim & Vocab Audit", mount: mountVocabTab });
})();
