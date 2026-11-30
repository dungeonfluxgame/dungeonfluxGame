// Loads the compiled package. All playground logic is Rust; this only starts it. The page loads
// this file as its one script (no inline script), so it runs under `script-src 'self'`.
const boot = document.getElementById("boot");
try {
  const { default: init } = await import("/playground/pkg/df_playground.js");
  await init();
  boot.remove();
} catch (error) {
  const reference = Array.from(crypto.getRandomValues(new Uint8Array(4)), (byte) => byte.toString(16).padStart(2, "0")).join("");
  console.error("boot failed " + reference, error);
  boot.textContent = "The game couldn't load. Please reload. (reference " + reference + ")";
  // development-only begin: the release build (development/release-page.py) leaves this out.
  // Only a development host (it says so in its capabilities) gets the build instructions.
  try {
    const offered = await (await fetch("/playground/capabilities.json")).json();
    if (offered.dev_surfaces === true) {
      boot.textContent += " Development: " + error + ". Rebuild the client, then reload.";
    }
  } catch (_) {
    // A host that cannot say gets the customer text only.
  }
  // development-only end
}
