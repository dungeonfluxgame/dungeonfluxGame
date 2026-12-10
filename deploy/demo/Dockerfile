# BuildKit builds this release for linux/amd64 in demo-release.yml.
FROM rust:1.98.1-bookworm@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS build

WORKDIR /src
# The repository .cargo/config.toml points target-dir at artifacts/; release paths below expect /src/target.
ENV CARGO_TARGET_DIR=/src/target
RUN rustup target add wasm32-unknown-unknown

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/usr/local/cargo/wasm-bindgen-target \
    CARGO_TARGET_DIR=/usr/local/cargo/wasm-bindgen-target \
      cargo install --locked --version 0.2.129 wasm-bindgen-cli

COPY . .

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release --no-default-features -p df-tools --bin df-transport-fixture && \
    apt-get update && apt-get install -y --no-install-recommends binutils python3 && \
    deploy/profiles/check-profile.sh demo deploy/profiles/demo.env /src/target/release/df-transport-fixture && \
    mkdir -p /opt/dungeonflux/bin && \
    cp /src/target/release/df-transport-fixture /opt/dungeonflux/bin/ && \
    cargo build --locked --release --no-default-features -p df-table-host --bin df-table && \
    cp /src/target/release/df-table /opt/dungeonflux/bin/ && \
    cargo build --locked --release -p df-tools --lib --target wasm32-unknown-unknown && \
    mkdir -p /opt/dungeonflux/web && \
    wasm-bindgen --target web --out-name df_tools --out-dir /opt/dungeonflux/web \
      /src/target/wasm32-unknown-unknown/release/df_tools.wasm && \
    cargo build --locked --release --no-default-features -p df-playground --lib --target wasm32-unknown-unknown && \
    mkdir -p /opt/dungeonflux/pkg-staging && \
    wasm-bindgen --target web --no-typescript --out-dir /opt/dungeonflux/pkg-staging \
      /src/target/wasm32-unknown-unknown/release/df_playground.wasm && \
    python3 -c '
import hashlib, json, pathlib, shutil, subprocess
root = pathlib.Path("/src")
staging = pathlib.Path("/opt/dungeonflux/pkg-staging")
assets = root / "assets/playground"
rel = json.loads((assets / "release_assets.json").read_text())
fixtures = json.loads((assets / "production_fixtures.json").read_text())
srd_manifest = root / "content/srd-5.2.1/manifest.json"
srd_dir = srd_manifest.parent
scripts = sorted(staging.glob("*.js"))
modules = sorted(staging.glob("*.wasm"))
assert len(scripts) == 1 and len(modules) == 1
shutil.copy2(assets / rel["page"], staging / rel["page"])
subprocess.run(["python3", str(root / "development/release-page.py"), str(assets / rel["boot"]), str(staging / rel["boot"]), scripts[0].name], check=True)
subprocess.run(["python3", str(root / "development/release-theme.py"), str(assets / rel["theme"]), str(staging / rel["theme"])], check=True)
dice_files = []
for name in rel["dice"]:
    shutil.copy2(assets / "dice" / name, staging / name)
    dice_files.append(staging / name)
shutil.copy2(srd_manifest, staging / "srd-manifest.json")
srd_files = [staging / "srd-manifest.json"]
for name in sorted(set(json.loads(srd_manifest.read_text())["files"].values())):
    shutil.copy2(srd_dir / name, staging / name)
    srd_files.append(staging / name)
fixture_files = []
for name in fixtures:
    shutil.copy2(assets / "fixtures" / name, staging / name)
    fixture_files.append(staging / name)
def entry(p):
    b = p.read_bytes()
    return {"name": p.name, "bytes": len(b), "sha256": hashlib.sha256(b).hexdigest()}
manifest = {
    "profile": "release",
    "roles": {"page": rel["page"], "theme": rel["theme"], "script": scripts[0].name, "module": modules[0].name, "boot": rel["boot"], "srd": "srd-manifest.json", "lobby": rel["lobby"]},
    "files": [entry(scripts[0]), entry(modules[0]), entry(staging / rel["boot"])],
    "pages": [entry(staging / rel["page"]), entry(staging / rel["theme"])],
    "dice": [entry(p) for p in dice_files],
    "fixtures": [entry(p) for p in fixture_files],
    "srd": [entry(p) for p in srd_files],
}
(staging / "manifest.json").write_text(json.dumps(manifest) + "\n")
subprocess.run(["python3", str(root / "development/release-install.py"), str(staging), "/opt/dungeonflux/pkg-release", "--", "/opt/dungeonflux/bin/df-table", "check-package"], check=True)
' && rm -rf /opt/dungeonflux/pkg-staging

ENV CARGO_PROFILE_RELEASE_OPT_LEVEL=z \
    CARGO_PROFILE_RELEASE_LTO=true \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_PANIC=abort
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release -p df-account-app --lib --target wasm32-unknown-unknown && \
    mkdir -p /opt/dungeonflux/app/assets && \
    wasm-bindgen --target web --no-typescript --out-name account_app \
      --out-dir /opt/dungeonflux/app/assets \
      /src/target/wasm32-unknown-unknown/release/df_account_app.wasm && \
    cat crates/df-account-app/web/css/base.css \
      crates/df-account-app/web/css/customer.css \
      crates/df-account-app/web/css/campaign.css \
      crates/df-account-app/web/css/admin.css > /opt/dungeonflux/app/assets/app.css && \
    printf 'import init from "/app/assets/account_app.js";\ninit({ module_or_path: "/app/assets/account_app_bg.wasm" });\n' \
      > /opt/dungeonflux/app/assets/boot.js && \
    cp crates/df-account-app/web/index.html /opt/dungeonflux/app/index.html && \
    cp docs/assets/establishing-harbor-canal-rowboat-bridge.webp /opt/dungeonflux/app/assets/landing.webp

ARG DF_SITE_ACCOUNTS_OPEN=false
RUN mkdir -p /opt/dungeonflux/site /opt/dungeonflux/assets && \
    DF_ACCOUNTS_OPEN="${DF_SITE_ACCOUNTS_OPEN}" bash deploy/scripts/build-site.sh docs /opt/dungeonflux/site && \
    cp -a assets/ui /opt/dungeonflux/assets/ui && \
    cp -a assets/canvas /opt/dungeonflux/assets/canvas && \
    cp -a assets/playground /opt/dungeonflux/assets/playground && \
    if [ -d assets/music ]; then cp -a assets/music /opt/dungeonflux/assets/music; fi

FROM scratch AS web-export
COPY --from=build /opt/dungeonflux/site /site
COPY --from=build /opt/dungeonflux/app /app

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e AS runtime
ENV MALLOC_ARENA_MAX=2 \
    DF_GAMEPLAY_LISTEN=0.0.0.0:63309 \
    DF_GAMEPLAY_PUBLIC_URL=https://dungeonflux.com \
    DF_GAMEPLAY_ALLOWED_ORIGINS=https://dungeonflux.com,https://www.dungeonflux.com \
    DF_GAMEPLAY_DATABASE_PORT=5432 \
    DF_GAMEPLAY_PACK_DIR=/opt/dungeonflux/content/harbor-journey \
    DF_GAMEPLAY_ADVENTURE_TABLES=/opt/dungeonflux/content/adventure-tables \
    DF_GAMEPLAY_VOICE_CASTING=/opt/dungeonflux/content/voice-casting.json \
    DF_GAMEPLAY_LOAD_DOTENV=off \
    DF_GAMEPLAY_HOME_VIDEO_CACHE=/tmp/home-video \
    DF_GAMEPLAY_MUSIC_CACHE=/tmp/music \
    DF_GAMEPLAY_VOICE_CACHE=/tmp/voice \
    DF_GAMEPLAY_TEXT_CACHE=/tmp/text

RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates \
      curl \
      libgcc-s1 \
      libstdc++6 \
      tzdata && \
    rm -rf /var/lib/apt/lists/* && \
    groupadd --system --gid 10001 dungeonflux && \
    useradd --system --uid 10001 --gid dungeonflux --no-create-home \
      --shell /usr/sbin/nologin dungeonflux && \
    install -d -o dungeonflux -g dungeonflux /opt/dungeonflux /tmp

COPY --from=build --chown=10001:10001 /opt/dungeonflux/bin/df-transport-fixture /usr/local/bin/df-transport-fixture
COPY --from=build --chown=10001:10001 /opt/dungeonflux/bin/df-table /usr/local/bin/df-table
COPY --from=build /src/deploy/profiles/check-profile.sh /usr/local/bin/check-profile.sh
COPY --from=build --chown=10001:10001 /opt/dungeonflux/web /opt/dungeonflux/web
COPY --from=build --chown=10001:10001 /opt/dungeonflux/pkg-release /opt/dungeonflux/pkg-release
COPY --from=build --chown=10001:10001 /opt/dungeonflux/assets /opt/dungeonflux/assets
COPY --from=build --chown=10001:10001 /opt/dungeonflux/site /opt/dungeonflux/site
COPY --from=build --chown=10001:10001 /opt/dungeonflux/app /opt/dungeonflux/app
COPY --from=build --chown=10001:10001 /src/content /opt/dungeonflux/content

# Fail the image build if any dynamic shared library required by the binaries is missing.
RUN ldd /usr/local/bin/df-transport-fixture && \
    ! ldd /usr/local/bin/df-transport-fixture | grep -q 'not found' && \
    ldd /usr/local/bin/df-table && \
    ! ldd /usr/local/bin/df-table | grep -q 'not found'

USER 10001:10001
WORKDIR /opt/dungeonflux
EXPOSE 63309
HEALTHCHECK --interval=30s --timeout=5s --start-period=90s --retries=3 \
  CMD ["/usr/bin/curl", "--fail", "--silent", "--show-error", "http://127.0.0.1:63309/gameplay"]
ENTRYPOINT ["/usr/local/bin/df-transport-fixture", "--gameplay-demo", "/opt/dungeonflux/web", "/opt/dungeonflux/assets/ui"]
