#!/usr/bin/env node
/**
 * Release entry point for both platforms.
 *
 * Windows: hands straight to scripts/release.ps1, which bumps the version,
 * builds the NSIS installer and publishes it to superheavy.
 *
 * Linux: the NSIS installer can only be built on Windows, so this copies the
 * checkout to the starship build box over SSH (key auth), runs the same
 * release.ps1 -NoPublish there, brings the installer and the bumped version
 * files back, and uploads to superheavy from here. The upload rules match
 * publish-update.ps1: hash sidecar first, then the installer, each replacing
 * its destination with a rename so a client never sees a partial file.
 *
 * Nothing is published if the build fails, and the local version files are
 * only bumped after the upload succeeds, so a failed upload can be retried
 * without skipping a version.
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
    const result = spawnSync(
        "powershell",
        [
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            releaseScript,
            ...process.argv.slice(2),
        ],
        { stdio: "inherit" },
    );
    process.exit(result.status ?? 1);
}

/** Build box. Override with RELEASE_BUILD_HOST / _USER / _HOME / _DIR. */
const buildHost = process.env.RELEASE_BUILD_HOST || "starship";
const buildUser = process.env.RELEASE_BUILD_USER || "brian";
const buildHome = (process.env.RELEASE_BUILD_HOME || "C:/Users/Rottmans").replace(/\\/g, "/");
const buildDir = (
    process.env.RELEASE_BUILD_DIR || `${buildHome}/projects/${app}`
).replace(/\\/g, "/");
const buildTarget = `${buildUser}@${buildHost}`;

/** Update host. Override with RELEASE_PUBLISH_HOST / _USER / _ROOT. */
const publishHost = process.env.RELEASE_PUBLISH_HOST || "superheavy";
const publishUser = process.env.RELEASE_PUBLISH_USER || "brian";
const publishRoot = process.env.RELEASE_PUBLISH_ROOT || "updates";
const publishTarget = `${publishUser}@${publishHost}`;

const sshOptions = ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10"];
const versionFiles = [
    "package.json",
    "package-lock.json",
    "src-tauri/tauri.conf.json",
    "src-tauri/Cargo.toml",
    "src-tauri/Cargo.lock",
];

function step(message) {
    console.log(`\n==> ${message}`);
}

function detail(message) {
    console.log(`    ${message}`);
}

function abort(message) {
    console.error(`\nrelease: ${message}`);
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

/** Quote for the POSIX shell used by ssh on the Linux update host. */
function posix(value) {
    return `'${value.replace(/'/g, `'\\''`)}'`;
}

function nextVersion(current, bump) {
    const match = /^(\d+)\.(\d+)\.(\d+)/.exec(current);
    const requested = bump.trim().replace(/^v/i, "");
    if (/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(requested)) return requested;
    if (!match) return requested;
    const major = Number(match[1]);
    const minor = Number(match[2]);
    const patch = Number(match[3]);
    if (requested === "patch") return `${major}.${minor}.${patch + 1}`;
    if (requested === "minor") return `${major}.${minor + 1}.0`;
    if (requested === "major") return `${major + 1}.0.0`;
    return requested;
}

function localVersion() {
    const config = JSON.parse(
        fs.readFileSync(path.join(repoRoot, "src-tauri/tauri.conf.json"), "utf8"),
    );
    return String(config.version).trim();
}

function parseOptions(argv) {
    const options = { bump: "patch", dryRun: false, bumpOnly: false, noPublish: false };
    const positional = [];
    for (const argument of argv) {
        if (argument === "--dry-run" || argument === "-DryRun") options.dryRun = true;
        else if (argument === "--bump-only" || argument === "-BumpOnly") options.bumpOnly = true;
        else if (argument === "--no-publish" || argument === "-NoPublish") options.noPublish = true;
        else if (argument === "-NoBuild") {
            abort("-NoBuild is Windows-only; on Linux the installer is always built on the build host.");
        } else if (argument === "-Bridge") {
            abort("-Bridge is Windows-only; it wraps the installer for clients older than 0.1.10.");
        } else if (argument === "--help" || argument === "-h") {
            console.log(
                [
                    "Usage: npm run release [patch|minor|major|X.Y.Z] [options]",
                    "",
                    "  -BumpOnly    update the version fields, skip the build",
                    "  -NoPublish   build the installer, do not upload it",
                    "  -DryRun      show what would happen",
                    "",
                    "Windows builds locally; Linux builds on starship over SSH.",
                    "Env: RELEASE_BUILD_HOST/_USER/_HOME/_DIR,",
                    "     RELEASE_PUBLISH_HOST/_USER/_ROOT",
                ].join("\n"),
            );
            process.exit(0);
        } else if (argument.startsWith("-")) abort(`Unknown option: ${argument}`);
        else positional.push(argument);
    }
    if (positional.length) options.bump = positional[0];
    if (!/^(patch|minor|major|v?\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?)$/i.test(options.bump)) {
        abort(`Bump must be patch, minor, major, or an explicit version such as 0.2.0.`);
    }
    return options;
}

const options = parseOptions(process.argv.slice(2));
const current = localVersion();
const target = nextVersion(current, options.bump);

if (options.dryRun) {
    step(`Would release ${app} ${current} -> ${target}`);
    detail(`build on ${buildTarget} at ${buildDir}`);
    detail(`publish ${options.noPublish || options.bumpOnly ? "(skipped)" : `to ${publishTarget}:${publishRoot}/${app}`}`);
    process.exit(0);
}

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
    const archive = path.join(os.tmpdir(), `rterminal-release-${randomUUID()}.tgz`);
    tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "rterminal-release-"));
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
    // the side that is guaranteed to have a key for the update host.
    const remoteFlag = options.bumpOnly ? "-BumpOnly" : "-NoPublish";
    step(
        options.bumpOnly
            ? `Bumping version fields to ${target} on ${buildHost}`
            : `Building ${app} ${target} on ${buildHost}`,
    );
    const build = await stream(
        buildTarget,
        powershellCommand(
            [
                "$ErrorActionPreference = 'Stop'",
                "$ProgressPreference = 'SilentlyContinue'",
                `$env:RUSTUP_HOME = '${buildHome}/.rustup'`,
                `$env:CARGO_HOME = '${buildHome}/.cargo'`,
                `$env:PATH = '${buildHome}/.cargo/bin;' + $env:PATH`,
                `& '${buildDir}/scripts/release.ps1' -Bump '${options.bump}'${remoteFlag ? ` ${remoteFlag}` : ""}`,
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
    if (remote.version !== target) {
        abort(`The build host reports version ${remote.version}, expected ${target}.`);
    }

    if (!options.bumpOnly) {
        const find = powershell(
            buildTarget,
            [
                `$installer = Get-ChildItem -LiteralPath '${buildDir}/src-tauri/target/release/bundle/nsis' -Filter ('*_${target}_*-setup.exe') | Sort-Object LastWriteTime -Descending | Select-Object -First 1`,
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
    }

    if (options.bumpOnly || options.noPublish) {
        // Keep the local checkout and bundle folder in step with the build.
        for (const file of versionFiles) {
            const result = scp([`${buildTarget}:${buildDir}/${file}`, path.join(repoRoot, file)]);
            if (result.status !== 0) abort(`Could not copy ${file} back.`);
        }
        if (localExe) {
            const bundle = path.join(repoRoot, "src-tauri/target/release/bundle/nsis");
            fs.mkdirSync(bundle, { recursive: true });
            const kept = path.join(bundle, path.basename(remote.installer));
            fs.copyFileSync(localExe, kept);
            step(`Built ${app} ${remote.version} (not published)`);
            detail(kept);
        } else {
            step(`Bumped ${app} to ${remote.version} (build skipped)`);
        }
        detail("Commit the version files when you are ready.");
        process.exit(0);
    }

    step(`Publishing ${installerName} to ${publishTarget}`);
    const publishLogin = ssh(publishTarget, "true");
    if (publishLogin.status !== 0) {
        abort(`Cannot log in to ${publishTarget}:\n${cleanOutput(publishLogin)}`);
    }

    const hash = createHash("sha256").update(fs.readFileSync(localExe)).digest("hex");
    const sidecar = `${localExe}.sha256`;
    fs.writeFileSync(sidecar, `${hash}  ${installerName}`);
    detail(`SHA-256 ${hash}`);

    const remoteDir = `${publishRoot}/${app}`;
    const remoteExe = `${remoteDir}/${installerName}`;
    const remoteSidecar = `${remoteExe}.sha256`;
    const mkdir = ssh(publishTarget, `mkdir -p ${posix(remoteDir)}`);
    if (mkdir.status !== 0) abort(`Could not create ${remoteDir}:\n${cleanOutput(mkdir)}`);

    const stamp = randomUUID().replace(/-/g, "");
    const tmpSidecar = `${remoteSidecar}.${stamp}.tmp`;
    const tmpExe = `${remoteExe}.${stamp}.tmp`;
    for (const [local, remotePath, label] of [
        [sidecar, tmpSidecar, "checksum"],
        [localExe, tmpExe, "installer"],
    ]) {
        const sent = scp([local, `${publishTarget}:${remotePath}`], {
            stdio: ["ignore", "inherit", "inherit"],
        });
        if (sent.status !== 0) abort(`Could not upload the ${label}.`);
    }
    // nginx runs as its own user under a 0755 tree, and scp lands files 0600;
    // make them world-readable or the update folder answers 403.
    const move = ssh(
        publishTarget,
        `mv -f ${posix(tmpSidecar)} ${posix(remoteSidecar)} && mv -f ${posix(tmpExe)} ${posix(remoteExe)} && chmod 644 ${posix(remoteSidecar)} ${posix(remoteExe)}`,
    );
    if (move.status !== 0) abort(`Could not move the files into place:\n${cleanOutput(move)}`);

    // Only now bump the checkout: a failed upload above left it untouched, so a
    // retry targets the same version instead of skipping one.
    for (const file of versionFiles) {
        const result = scp([`${buildTarget}:${buildDir}/${file}`, path.join(repoRoot, file)]);
        if (result.status !== 0) abort(`Could not copy ${file} back.`);
    }

    step(`Published ${app} ${remote.version}`);
    detail(`Installer: http://${publishHost}:8099/${app}/${installerName}`);
    detail(`Checksum:  http://${publishHost}:8099/${app}/${installerName}.sha256`);
    detail("Running copies offer it on their next launch (Settings > About > Check for updates tests it now).");
    detail("Commit the version files when you are ready.");
} finally {
    if (tempDir) fs.rmSync(tempDir, { recursive: true, force: true });
}
