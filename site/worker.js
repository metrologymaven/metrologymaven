// Thin front for the static site: redirects retired consultancy URLs,
// counts page views server-side (no cookies), then serves the static build.
const RETIRED = [/^\/notes(\/|$)/, /^\/services\/?$/, /^\/examples\/?$/, /^\/catalogue\/?$/,
  /^\/zeiss-inspect-automation\/?$/, /^\/thanks\/?$/];

// Static assets ignore Range requests, and a video element needs them to seek.
// Answers one byte range of a complete video file; anything else passes through.
function ranged(request, res) {
  const type = res.headers.get("content-type") || "";
  if (!type.startsWith("video/") || res.status !== 200 || request.method !== "GET") return res;
  return slice(request, res);
}

async function slice(request, res) {
  const headers = new Headers(res.headers);
  headers.set("Accept-Ranges", "bytes");
  const asked = /^bytes=(\d*)-(\d*)$/.exec((request.headers.get("range") || "").trim());
  const reversed = asked && asked[1] && asked[2] && Number(asked[2]) < Number(asked[1]);
  // If-Range asks for the part only if the file is still the same one, named by a strong ETag.
  const same = request.headers.get("if-range");
  const changed = same !== null && (same.startsWith("W/") || same !== res.headers.get("etag"));
  if (!asked || (!asked[1] && !asked[2]) || reversed || changed) {
    return new Response(res.body, { status: 200, headers });
  }
  const body = await res.arrayBuffer();
  const size = body.byteLength;
  const first = asked[1] ? Number(asked[1]) : Math.max(0, size - Number(asked[2]));
  const last = asked[1] && asked[2] ? Math.min(Number(asked[2]), size - 1) : size - 1;
  headers.delete("Content-Length");
  if (first >= size) {
    headers.set("Content-Range", `bytes */${size}`);
    return new Response(null, { status: 416, headers });
  }
  headers.set("Content-Range", `bytes ${first}-${last}/${size}`);
  return new Response(body.slice(first, last + 1), { status: 206, headers });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.hostname === "www.metrologymaven.io") {
      url.hostname = "metrologymaven.io";
      return Response.redirect(url.toString(), 301);
    }
    if (RETIRED.some((re) => re.test(url.pathname))) {
      return Response.redirect(`${url.origin}/`, 301);
    }
    const res = await ranged(request, await env.ASSETS.fetch(request));
    try {
      const type = res.headers.get("content-type") || "";
      if (request.method === "GET" && type.startsWith("text/html") && env.SITE_AE) {
        const ref = request.headers.get("referer");
        env.SITE_AE.writeDataPoint({
          blobs: [url.pathname, request.cf?.country || "", ref ? new URL(ref).hostname : ""],
          doubles: [res.status],
          indexes: [url.pathname.slice(0, 96)],
        });
      }
    } catch (_) { /* analytics must never break a page */ }
    const out = new Response(res.body, res);
    out.headers.set("X-Content-Type-Options", "nosniff");
    out.headers.set("Referrer-Policy", "strict-origin-when-cross-origin");
    const isGuide = url.pathname === "/guide" || url.pathname.startsWith("/guide/");
    const scriptSrc = isGuide ? "'self' 'wasm-unsafe-eval'" : "'none'";
    out.headers.set("Content-Security-Policy", `default-src 'self'; img-src 'self' data:; style-src 'self'; script-src ${scriptSrc}; frame-ancestors 'none'; base-uri 'none'`);
    return out;
  },
};
