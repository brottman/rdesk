#!/usr/bin/env node
/**
 * Publish entry point for both platforms (`npm run publish`).
 *
 * Windows: hands straight to scripts/release.ps1 -NoBump, which builds the
 * NSIS installer and publishes the current version as a GitHub release.
 *
 * Linux: the NSIS installer can only be built on Windows, so this copies the
 * checkout to a dedicated build directory on the starship build box over SSH
 * (key auth), runs the same release.ps1 -NoPublish -NoBump there, brings the
 * installer back, and publishes the GitHub release from here. The separate build
 * directory keeps the git checkout on starship clean. Like publish-update.ps1 it
 * uploads the checksum next to the installer, and republishing a version
 * replaces same-named assets so a retry never leaves two of them behind.
 *
 * The version is bumped with the code change (see AGENTS.md), not by this
 * script. Nothing is published if the build fails.
 */
import { spawn, spawnSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const releaseScript = path.join(repoRoot, "scripts", "release.ps1");

/** The update key in publish-update.ps1 must match APP_KEY in updates.rs. */
function detectAppKey() {
    const publisher = fs.readFileSync(path.join(repoRoot, "scripts", "publish-update.ps1"), "utf8");
    const match = /^\s*\$app\s*=\s*'([^']+)'/m.exec(publisher);
    if (match) return match[1];
    const manifest = JSON.parse(fs.readFileSync(path.join(repoRoot, "package.json"), "utf8"));
    return String(manifest.name);
}

const app = detectAppKey();

// Everything below the Windows hand-off is Linux-only.
if (process.platform === "win32") {
    if (process.argv.includes("--bump-only") || process.argv.includes("-BumpOnly")) {
        abort("Version bumps are part of the code change now; -BumpOnly is no longer supported.");
    }
    const stray = process.argv.slice(2).find((argument) => !argument.startsWith("-"));
    if (stray) {
        abort(
            [
                `"${stray}" is not an option: publishing does not bump the version.`,
                "Bump the version fields with the code change, then run `npm run publish`.",
            ].join("\n"),
        );
    }
    const result = spawnSync(
        "powershell",
        [
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            releaseScript,
            ...process.argv.slice(2),
            // Publish the version already in the tree; the agent bumps it with
            // the code change instead of the release script bumping it again.
            "-NoBump",
        ],
        { stdio: "inherit" },
    );
    process.exit(result.status ?? 1);
}

/** Build box. Override with RELEASE_BUILD_HOST / _USER / _HOME / _DIR. */
const buildHost = process.env.RELEASE_BUILD_HOST || "starship";
const buildUser = process.env.RELEASE_BUILD_USER || "brian";
const buildHome = (process.env.RELEASE_BUILD_HOME || "C:/Users/Rottmans").replace(/\\/g, "/");
// Keep builds out of the git checkout on the build box. This directory is
// persistent so Cargo's target cache and node_modules stay warm between
// releases, but syncing it never makes the checkout look modified.
const buildDir = (
    process.env.RELEASE_BUILD_DIR || `${buildHome}/projects/${app}-build`
).replace(/\\/g, "/");
const buildTarget = `${buildUser}@${buildHost}`;

/** Release target. Override with RELEASE_PUBLISH_REPO. */
const publishRepo = process.env.RELEASE_PUBLISH_REPO || "brottman/rdesk";
const publishApi = `https://api.github.com/repos/${publishRepo}`;
const publishUploads = `https://uploads.github.com/repos/${publishRepo}`;

const sshOptions = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"];

function step(message) {
    console.log(`\n==> ${message}`);
}

function detail(message) {
    console.log(`    ${message}`);
}

function abort(message) {
    console.error(`\npublish: ${message}`);
    process.exit(1);
}

function run(command, args, options = {}) {
    const result = spawnSync(command, args, { encoding: "utf8", ...options });
    if (result.error) abort(`Could not start ${command}: ${result.error.message}`);
    return result;
}

/** PowerShell's progress stream serialises CLIXML onto stderr. Drop the noise. */
function cleanOutput(result) {
    const text = `${result.stdout ?? ""}\n${result.stderr ?? ""}`;
    return text
        .split(/\r?\n/)
        .filter((line) => !CLIXML_MARKERS.test(line))
        .join("\n")
        .trim();
}

function ssh(target, command, options = {}) {
    return run("ssh", [...sshOptions, target, command], options);
}

function scp(args, options = {}) {
    return run("scp", ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", ...args], options);
}

/** PowerShell's progress/information records serialise as CLIXML on stderr. */
const CLIXML_MARKERS = /#< CLIXML|<Objs|<\/Objs|N="TimeGenerated"/;

/** Run a PowerShell script on a Windows host without shell-quoting games. */
function powershellCommand(script) {
    const encoded = Buffer.from(script, "utf16le").toString("base64");
    return `powershell -NoProfile -NonInteractive -OutputFormat Text -ExecutionPolicy Bypass -EncodedCommand ${encoded}`;
}

function powershell(target, script, options = {}) {
    return ssh(target, powershellCommand(script), options);
}

/** GitHub API headers. Returns the status and the parsed body, if any. */
async function githubRequest(token, method, url, body) {
    const headers = {
        Authorization: `Bearer ${token}`,
        Accept: "application/vnd.github+json",
        "X-GitHub-Api-Version": "2022-11-28",
        "User-Agent": `${app}-publisher`,
    };
    if (body !== undefined) headers["Content-Type"] = "application/json; charset=utf-8";
    const response = await fetch(url, {
        method,
        headers,
        body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await response.text();
    let parsed = null;
    try {
        parsed = text ? JSON.parse(text) : null;
    } catch {
        parsed = null;
    }
    return { ok: response.ok, status: response.status, text, data: parsed };
}

/**
 * Create (or reuse) the release for this version and upload its assets.
 *
 * A release is published rather than drafted, so running copies see it on their
 * next check. The tag is created from the version, which is why the version has
 * to be bumped before publishing. Republishing the same version replaces
 * same-named assets and leaves the rest alone, so a failed upload can simply be
 * retried. Runs on the release machine, so the installer is read into memory
 * once rather than streamed.
 */
async function publishRelease({ token, tag, version, assets }) {
    // User-facing name follows the build-number scheme (1.0.<build> shows as
    // "build <build>"); the tag and asset names keep the semver version.
    const buildMatch = /^1\.0\.(\d+)$/.exec(version);
    const displayName = buildMatch ? `${app} build ${buildMatch[1]}` : `${app} ${version}`;
    step(`Creating release ${tag} on ${publishRepo}`);
    const created = await githubRequest(token, "POST", `${publishApi}/releases`, {
        tag_name: tag,
        name: displayName,
        body: [
            displayName,
            "",
            `Copies of ${app} older than this version offer it on their next launch.`,
        ].join("\n"),
        draft: false,
        prerelease: false,
    });

    let release = created.data;
    if (!created.ok) {
        const existing = await githubRequest(token, "GET", `${publishApi}/releases/tags/${tag}`);
        if (!existing.ok || !existing.data?.id) {
            abort(`Could not create the release:\n${created.text.trim()}`);
        }
        release = existing.data;
        detail(`reusing the existing release (id ${release.id})`);
    }
    if (!release?.id) abort("GitHub did not return a release id.");

    const listed = await githubRequest(token, "GET", `${publishApi}/releases/${release.id}/assets`);
    const previous = listed.ok && Array.isArray(listed.data) ? listed.data : [];
    for (const [name] of assets) {
        for (const asset of previous.filter((item) => item.name === name)) {
            detail(`removing the previous ${asset.name}`);
            await githubRequest(token, "DELETE", `${publishApi}/releases/${release.id}/assets/${asset.id}`);
        }
    }

    const uploaded = [];
    for (const [name, file] of assets) {
        step(`Uploading ${name}`);
        detail(`${(fs.statSync(file).size / 1024 / 1024).toFixed(1)} MB`);
        const body = fs.readFileSync(file);
        const response = await fetch(
            `${publishUploads}/releases/${release.id}/assets?name=${encodeURIComponent(name)}`,
            {
                method: "POST",
                headers: {
                    Authorization: `Bearer ${token}`,
                    Accept: "application/vnd.github+json",
                    "Content-Type": "application/octet-stream",
                    "User-Agent": `${app}-publisher`,
                },
                body,
            },
        );
        if (!response.ok) {
            abort(`Uploading ${name} failed (${response.status}):\n${await response.text()}`);
        }
        const asset = await response.json();
        uploaded.push(asset.browser_download_url ?? name);
    }

    return uploaded;
}

/**
 * Stream a remote command to this terminal. PowerShell repeats every Write-Host
 * line as a serialised CLIXML blob on stderr when its output is redirected, so
 * drop those records while leaving real stderr (build errors) visible.
 */
function stream(target, command) {
    return new Promise((resolve, reject) => {
        const child = spawn("ssh", [...sshOptions, target, command], {
            stdio: ["ignore", "pipe", "pipe"],
        });
        let pending = "";
        child.stdout.on("data", (chunk) => process.stdout.write(chunk));
        child.stderr.on("data", (chunk) => {
            pending += chunk.toString();
            const lines = pending.split(/\r?\n/);
            pending = lines.pop() ?? "";
            for (const line of lines) {
                if (!CLIXML_MARKERS.test(line)) process.stderr.write(`${line}\n`);
            }
        });
        child.on("error", reject);
        child.on("close", (code) => {
            if (pending && !CLIXML_MARKERS.test(pending)) {
                process.stderr.write(pending);
            }
            resolve(code ?? 1);
        });
    });
}

function localVersion() {
    const config = JSON.parse(
        fs.readFileSync(path.join(repoRoot, "src-tauri/tauri.conf.json"), "utf8"),
    );
    return String(config.version).trim();
}

function findOsslsigncode() {
    const configured = (process.env.OSSLSIGNCODE || "").trim();
    if (configured) {
        if (!fs.existsSync(configured)) abort(`OSSLSIGNCODE does not exist: ${configured}`);
        return configured;
    }
    const probe = spawnSync("osslsigncode", ["--version"], { encoding: "utf8" });
    if (!probe.error && probe.status === 0) return "osslsigncode";
    const cached = path.join(os.tmpdir(), "rdesk-osslsigncode-path");
    if (fs.existsSync(cached)) {
        const value = fs.readFileSync(cached, "utf8").trim();
        if (value && fs.existsSync(value)) return value;
    }
    const nix = spawnSync(
        "nix",
        ["build", "--no-link", "--print-out-paths", "nixpkgs#osslsigncode"],
        { encoding: "utf8" },
    );
    const out = (nix.stdout || "").trim().split(/\r?\n/).pop() || "";
    const tool = out ? path.join(out, "bin", "osslsigncode") : "";
    if (nix.status === 0 && tool && fs.existsSync(tool)) {
        try {
            fs.writeFileSync(cached, tool);
        } catch {
            // The cache is only a speed-up; rebuild discovery next time.
        }
        return tool;
    }
    abort(
        "osslsigncode was not found. Install it on PATH or set OSSLSIGNCODE.",
    );
}

/**
 * Authenticode-sign the Windows installer with the rDesk code-signing
 * certificate. The private PFX/password stay on this machine; only the signed
 * installer is uploaded.
 */
function signInstaller(file, scratchDir, signing) {
    const tool = findOsslsigncode();
    step(`Authenticode-signing ${path.basename(file)}`);
    const signed = `${file}.signed`;
    const args = [
        "sign",
        "-pkcs12",
        signing.pfx,
        "-pass",
        signing.password,
        "-n",
        "rDesk",
        "-i",
        "https://github.com/brottman/rdesk",
        "-h",
        "sha256",
    ];
    if (signing.timestampUrl) args.push("-ts", signing.timestampUrl);
    args.push("-in", file, "-out", signed);
    const result = spawnSync(tool, args, { encoding: "utf8" });
    if (result.status !== 0) {
        fs.rmSync(signed, { force: true });
        abort(
            `Authenticode signing failed:\n${`${result.stdout ?? ""}\n${result.stderr ?? ""}`.trim()}`,
        );
    }
    fs.renameSync(signed, file);

    let certPath = signing.cert;
    if (!certPath || !fs.existsSync(certPath)) {
        const derPath = path.join(repoRoot, "docs/rdesk-codesign.cer");
        if (fs.existsSync(derPath)) {
            const body = fs
                .readFileSync(derPath)
                .toString("base64")
                .match(/.{1,64}/g)
                .join("\n");
            certPath = path.join(scratchDir, "rdesk-codesign.pem");
            fs.writeFileSync(
                certPath,
                `-----BEGIN CERTIFICATE-----\n${body}\n-----END CERTIFICATE-----\n`,
            );
        }
    }
    const verifyArgs = ["verify", "-in", file];
    if (certPath && fs.existsSync(certPath)) verifyArgs.push("-CAfile", certPath);
    const verify = spawnSync(tool, verifyArgs, { encoding: "utf8" });
    const output = `${verify.stdout ?? ""}\n${verify.stderr ?? ""}`;
    if (verify.status !== 0 || !/Signature verification: ok/.test(output)) {
        abort(`Signed installer failed Authenticode verification:\n${output.trim()}`);
    }
    detail("Authenticode signature verified");
}

function parseOptions(argv) {
    const options = { dryRun: false, noPublish: false };
    for (const argument of argv) {
        if (argument === "--dry-run" || argument === "-DryRun") options.dryRun = true;
        else if (argument === "--bump-only" || argument === "-BumpOnly") {
            abort("Version bumps are part of the code change now; -BumpOnly is no longer supported.");
        } else if (argument === "--no-publish" || argument === "-NoPublish") options.noPublish = true;
        else if (argument === "-NoBuild") {
            abort("-NoBuild is Windows-only; on Linux the installer is always built on the build host.");
        } else if (argument === "-Bridge") {
            abort("-Bridge is Windows-only; it wraps the installer for clients older than 0.1.10.");
        } else if (argument === "--help" || argument === "-h") {
            console.log(
                [
                    "Usage: npm run publish [options]",
                    "",
                    "Publishes the version already in the tree. Bump the version with the",
                    "code change first; publishing never changes it.",
                    "",
                    "  -NoPublish   build the installer, do not upload it",
                    "  -DryRun      show what would happen",
                    "",
                    "Windows builds locally; Linux builds in a separate directory on starship over SSH.",
                    "Env: RELEASE_BUILD_HOST/_USER/_HOME/_DIR,",
                    "     RELEASE_PUBLISH_REPO,",
                    "     RDESK_SIGN_PFX / RDESK_SIGN_PASSWORD / RDESK_SIGN_TIMESTAMP_URL,",
                    "     GITHUB_TOKEN (or GH_TOKEN) with contents:write on the repository",
                ].join("\n"),
            );
            process.exit(0);
        } else if (!argument.startsWith("-")) {
            abort(
                [
                    `"${argument}" is not an option: publishing does not bump the version.`,
                    "Bump the version fields with the code change, then run `npm run publish`.",
                ].join("\n"),
            );
        } else abort(`Unknown option: ${argument}`);
    }
    return options;
}

const options = parseOptions(process.argv.slice(2));
const current = localVersion();

// Person install file: RDESK_RELAY_URL/RDESK_RELAY_SECRET and
// RDESK_MASTER_PASSWORD in the environment are compiled into this build
// (rdesk-core's baked_relay / baked_master_password). Such a build embeds the
// shared relay secret and/or the host password, so it is local-only and must
// never be uploaded to GitHub — refuse to publish it.
const bakedRelayUrl = (process.env.RDESK_RELAY_URL || "").trim();
const bakedRelaySecret = (process.env.RDESK_RELAY_SECRET || "").trim();
const bakedRelay = bakedRelayUrl.length > 0 || bakedRelaySecret.length > 0;
const bakedMasterPassword = (process.env.RDESK_MASTER_PASSWORD || "").trim();
if (bakedRelay) {
    if (bakedRelayUrl.length === 0 || bakedRelaySecret.length === 0) {
        abort("Set both RDESK_RELAY_URL and RDESK_RELAY_SECRET to bake a relay, or neither.");
    }
    if (bakedRelayUrl.includes("'") || bakedRelaySecret.includes("'")) {
        abort("The baked relay settings cannot contain a single quote.");
    }
}
if (bakedMasterPassword) {
    if (bakedMasterPassword.length < 12 || bakedMasterPassword.length > 64) {
        abort("RDESK_MASTER_PASSWORD must be between 12 and 64 characters.");
    }
    if (bakedMasterPassword.includes("'")) {
        abort("The baked master password cannot contain a single quote.");
    }
}
if ((bakedRelay || bakedMasterPassword) && !options.noPublish) {
    abort("Refusing to publish a build with a baked relay or master password. Run with -NoPublish.");
}

const defaultSignPfx = path.join(
    os.homedir(),
    "projects",
    "dotfiles",
    ".secrets",
    "rdesk-codesign.pfx",
);
const signPfx =
    (process.env.RDESK_SIGN_PFX || "").trim() ||
    (fs.existsSync(defaultSignPfx) ? defaultSignPfx : "");
let signPassword = (process.env.RDESK_SIGN_PASSWORD || "").trim();
if (!signPassword && signPfx) {
    const siblingPass = signPfx.replace(/\.pfx$/i, ".pass");
    if (fs.existsSync(siblingPass)) {
        signPassword = fs.readFileSync(siblingPass, "utf8").trim();
    }
}
const signCert =
    (process.env.RDESK_SIGN_CERT || "").trim() ||
    (signPfx ? signPfx.replace(/\.pfx$/i, ".crt") : "");
const signTimestampUrl = (
    process.env.RDESK_SIGN_TIMESTAMP_URL || "http://timestamp.digicert.com"
).trim();
const signing = signPfx ? { pfx: signPfx, password: signPassword, cert: signCert, timestampUrl: signTimestampUrl } : null;

if (options.dryRun) {
    step(`Would publish ${app} ${current} (no version bump)`);
    detail(`build on ${buildTarget} at ${buildDir}`);
    detail(`publish ${options.noPublish ? "(skipped)" : `to ${publishRepo} releases`}`);
    if (signing) detail(`sign installer with ${signing.pfx}`);
    process.exit(0);
}

if (!signing) {
    abort(
        [
            "No Windows code-signing certificate was found.",
            "Set RDESK_SIGN_PFX and RDESK_SIGN_PASSWORD, or place the PFX in",
            `${defaultSignPfx} (password in the sibling .pass file).`,
        ].join("\n"),
    );
}
if (!fs.existsSync(signing.pfx)) abort(`Signing certificate not found: ${signing.pfx}`);
if (!signing.password) abort("Set RDESK_SIGN_PASSWORD (or the sibling .pass file) for the signing certificate.");

step(`Build host ${buildTarget}`);
const login = ssh(buildTarget, "echo ok");
if (login.status !== 0) {
    abort(
        [
            `Cannot log in to ${buildTarget}.`,
            `Add this laptop's key to that account, then retry:`,
            `  ${cleanOutput(login)}`,
        ].join("\n"),
    );
}

let localExe = null;
let installerName = null;
let tempDir = null;

try {
    step(`Copying ${repoRoot} to ${buildDir}`);
    const archive = path.join(os.tmpdir(), `${app}-release-${randomUUID()}.tgz`);
    tempDir = fs.mkdtempSync(path.join(os.tmpdir(), `${app}-release-`));
    const tar = run(
        "tar",
        [
            "-czf",
            archive,
            "--exclude=./node_modules",
            "--exclude=./dist",
            "--exclude=./.git",
            "--exclude=./src-tauri/target",
            "--exclude=./src-tauri/gen",
            "--exclude=./result",
            ".",
        ],
        { cwd: repoRoot, stdio: ["ignore", "inherit", "inherit"] },
    );
    if (tar.status !== 0) abort("Could not archive the checkout.");

    const remoteArchive = `${buildDir}/.release-src.tgz`;
    const ensureDir = powershell(
        buildTarget,
        `New-Item -ItemType Directory -Force -Path '${buildDir}' | Out-Null`,
    );
    if (ensureDir.status !== 0) {
        abort(`Could not create ${buildDir} on ${buildHost}:\n${cleanOutput(ensureDir)}`);
    }
    const upload = scp([archive, `${buildTarget}:${remoteArchive}`], {
        stdio: ["ignore", "inherit", "inherit"],
    });
    fs.rmSync(archive, { force: true });
    if (upload.status !== 0) abort("Could not copy the checkout to the build host.");

    // The build runs as `brian` against the Rottmans checkout, so point the
    // Rust tools at that profile and reuse its crates instead of downloading.
    const remoteBuild = (script) =>
        powershell(
            buildTarget,
            [
                "$ErrorActionPreference = 'Stop'",
                "$ProgressPreference = 'SilentlyContinue'",
                `$env:RUSTUP_HOME = '${buildHome}/.rustup'`,
                `$env:CARGO_HOME = '${buildHome}/.cargo'`,
                `$env:PATH = '${buildHome}/.cargo/bin;' + $env:PATH`,
                script,
            ].join("\n"),
        );

    // Reinstall dependencies only when the lockfile actually changed.
    const localLock = createHash("sha256")
        .update(fs.readFileSync(path.join(repoRoot, "package-lock.json")))
        .digest("hex");
    const remoteLock = powershell(
        buildTarget,
        `(Get-FileHash -LiteralPath '${buildDir}/package-lock.json' -Algorithm SHA256).Hash.ToLowerInvariant()`,
    );
    const lockChanged = remoteLock.status !== 0 || remoteLock.stdout.trim().toLowerCase() !== localLock;

    const extract = remoteBuild(
        [
            `tar -xzf '${buildDir}/.release-src.tgz' -C '${buildDir}'`,
            `if ($LASTEXITCODE -ne 0) { throw 'Could not unpack the checkout.' }`,
            `Remove-Item -LiteralPath '${buildDir}/.release-src.tgz' -Force`,
        ].join("\n"),
    );
    if (extract.status !== 0) abort(`Could not unpack the checkout:\n${cleanOutput(extract)}`);

    if (lockChanged) {
        step("Dependencies changed; running npm ci on the build host");
        const install = remoteBuild(
            `Set-Location -LiteralPath '${buildDir}'` + "\n" + "& npm ci\n" + "exit 0",
        );
        if (install.status !== 0) abort(`npm ci failed:\n${cleanOutput(install)}`);
    }

    // The build box only builds: uploading happens from this machine, which is
    // the side that is guaranteed to have a key for the update host. The build
    // directory keeps the version already in the tree, so release never bumps.
    step(`Building ${app} ${current} on ${buildHost}`);
    const build = await stream(
        buildTarget,
        powershellCommand(
            [
                "$ErrorActionPreference = 'Stop'",
                "$ProgressPreference = 'SilentlyContinue'",
                `$env:RUSTUP_HOME = '${buildHome}/.rustup'`,
                `$env:CARGO_HOME = '${buildHome}/.cargo'`,
                `$env:PATH = '${buildHome}/.cargo/bin;' + $env:PATH`,
                ...(bakedRelay
                    ? [
                          `$env:RDESK_RELAY_URL = '${bakedRelayUrl}'`,
                          `$env:RDESK_RELAY_SECRET = '${bakedRelaySecret}'`,
                      ]
                    : []),
                ...(bakedMasterPassword
                    ? [`$env:RDESK_MASTER_PASSWORD = '${bakedMasterPassword}'`]
                    : []),
                `& '${buildDir}/scripts/release.ps1' -NoPublish -NoBump`,
                "exit 0",
            ].join("\n"),
        ),
    );
    if (build !== 0) {
        abort(`The build failed on ${buildHost}. Nothing was published.`);
    }

    const info = powershell(
        buildTarget,
        [
            `$config = Get-Content -LiteralPath '${buildDir}/src-tauri/tauri.conf.json' -Raw | ConvertFrom-Json`,
            "[pscustomobject]@{ version = [string]$config.version } | ConvertTo-Json -Compress",
        ].join("\n"),
    );
    const infoText = info.stdout.trim().split(/\r?\n/).pop();
    let remote = null;
    try {
        remote = JSON.parse(infoText);
    } catch {
        abort(`Could not read the build result:\n${cleanOutput(info)}`);
    }
    if (remote.version !== current) {
        abort(`The build host reports version ${remote.version}, expected ${current}.`);
    }

    const find = powershell(
        buildTarget,
        [
            `$installer = Get-ChildItem -LiteralPath '${buildDir}/src-tauri/target/release/bundle/nsis' -Filter ('*_${current}_*-setup.exe') | Sort-Object LastWriteTime -Descending | Select-Object -First 1`,
            "if (-not $installer) { throw 'No installer for this version.' }",
            "$installer.FullName -replace '\\\\', '/'",
        ].join("\n"),
    );
    const remoteInstaller = find.stdout.trim().split(/\r?\n/).pop();
    if (find.status !== 0 || !remoteInstaller) {
        abort(`Could not find the installer on ${buildHost}:\n${cleanOutput(find)}`);
    }
    remote.installer = remoteInstaller;

    step(`Copying ${path.basename(remote.installer)} back`);
    const download = scp([`${buildTarget}:${remote.installer}`, tempDir], {
        stdio: ["ignore", "inherit", "inherit"],
    });
    if (download.status !== 0) abort("Could not copy the installer back.");

    installerName = `${app}-${remote.version}.exe`;
    localExe = path.join(tempDir, installerName);
    fs.renameSync(path.join(tempDir, path.basename(remote.installer)), localExe);
    detail(`${installerName} (${(fs.statSync(localExe).size / 1024 / 1024).toFixed(1)} MB)`);

    signInstaller(localExe, tempDir, signing);

    if (options.noPublish) {
        const bundle = path.join(repoRoot, "src-tauri/target/release/bundle/nsis");
        fs.mkdirSync(bundle, { recursive: true });
        const kept = path.join(bundle, path.basename(remote.installer));
        fs.copyFileSync(localExe, kept);
        step(`Built ${app} ${remote.version} (not published)`);
        detail(kept);
        process.exit(0);
    }

    step(`Publishing ${installerName} to ${publishRepo} releases`);

    const token = (process.env.GITHUB_TOKEN || process.env.GH_TOKEN || "").trim();
    if (!token) {
        abort(
            [
                "Set GITHUB_TOKEN (or GH_TOKEN) to a token with contents:write on the repository.",
                "Nothing was published; the installer is still in the bundle folder.",
            ].join("\n"),
        );
    }

    const hash = createHash("sha256").update(fs.readFileSync(localExe)).digest("hex");
    const sidecar = `${localExe}.sha256`;
    fs.writeFileSync(sidecar, `${hash}  ${installerName}`);
    detail(`SHA-256 ${hash}`);

    const tag = `v${remote.version}`;
    const uploaded = await publishRelease({
        token,
        tag,
        version: remote.version,
        assets: [
            [installerName, localExe],
            [`${installerName}.sha256`, sidecar],
        ],
    });

    step(`Published ${app} ${remote.version}`);
    detail(`Release:   https://github.com/${publishRepo}/releases/tag/${tag}`);
    for (const asset of uploaded) detail(`Installer: ${asset}`);
    detail("Running copies offer it on their next launch (Settings > Updates > Check for updates tests it now).");
} finally {
    if (tempDir) fs.rmSync(tempDir, { recursive: true, force: true });
}
