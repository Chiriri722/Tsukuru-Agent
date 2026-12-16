#!/usr/bin/env node
// Development launcher. Preserve the caller's working directory for relative request paths.
const path = require('node:path');
const { spawnSync } = require('node:child_process');
const root = path.resolve(__dirname, '..');
const build = spawnSync('cargo', ['build', '--release', '--locked', '--manifest-path', 'rust/Cargo.toml',
  '-p', 'tsukuru-agent', '--bin', 'tsukuru-agent'], { cwd: root, stdio: ['ignore', 'inherit', 'inherit'], windowsHide: true });
if (build.error) throw build.error;
if (build.status !== 0) process.exit(build.status ?? 1);
const program = path.join(root, 'rust/target/release', process.platform === 'win32' ? 'tsukuru-agent.exe' : 'tsukuru-agent');
const child = spawnSync(program, process.argv.slice(2), { stdio: 'inherit', windowsHide: true });
if (child.error) throw child.error;
process.exitCode = child.status ?? 1;
