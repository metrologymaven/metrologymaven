// Chromium needs two extra inherited descriptors (3 and 4). Node sets them
// up on Windows and Unix without native code or any external packages.
// Forward only the unmodified, NUL-delimited DevTools byte streams.
const { spawn } = require("node:child_process");
const browser = spawn(process.argv[1], process.argv.slice(2), {
    stdio: ["ignore", "ignore", "ignore", "pipe", "pipe"],
    windowsHide: true,
});
browser.once("error", error => {
    console.error(error.message);
    process.exit(1);
});
browser.once("exit", code => {
    process.stdin.destroy();
    process.exitCode = code ?? 1;
});
const stop = () => { if (browser.exitCode === null) browser.kill(); };
process.stdin.once("end", () => setTimeout(stop, 400).unref());
for (const stream of [process.stdin, process.stdout, browser.stdio[3], browser.stdio[4]]) {
    stream.once("error", stop);
}
process.stdin.pipe(browser.stdio[3]);
browser.stdio[4].pipe(process.stdout);
