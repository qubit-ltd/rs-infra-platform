"""Fetch the official review implementation and dispatch to an immutable checkout."""

import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


REPOSITORY = 'https://github.com/qubit-ltd/rs-infra-style.git'
MAIN = 'refs/heads/main'
CLI = 'review/cli-scripts/rust_style_review.py'
SKILL_SCRIPTS = 'review/dot-agents/skills/reviewing-rust-code-style/scripts'
COMMANDS = {
    'cli': CLI,
    'project-cli': CLI,
    'standard': f'{SKILL_SCRIPTS}/rust_style_standard.py',
    'session': f'{SKILL_SCRIPTS}/review-session.py',
    'check': f'{SKILL_SCRIPTS}/style-check.sh',
}


def git(*args, cwd=None):
    env = {key: value for key, value in os.environ.items() if not key.startswith('GIT_')}
    env['GIT_TERMINAL_PROMPT'] = '0'
    result = subprocess.run(['git', *args], cwd=cwd, env=env, capture_output=True, timeout=60)
    if result.returncode:
        raise RuntimeError(result.stderr.decode(errors='replace').strip() or f'git {args[0]} failed')
    return result.stdout.decode().strip()


def complete(checkout, revision):
    return ((checkout / CLI).is_file()
            and git('rev-parse', 'HEAD', cwd=checkout) == revision
            and not git('status', '--porcelain', '--untracked-files=all', '--',
                        'review/', 'doc/style-standard/', cwd=checkout))


def current_checkout(*, allow_offline=False):
    cache = Path(os.environ.get('XDG_CACHE_HOME') or Path.home() / '.cache')
    if not cache.is_absolute():
        raise ValueError('XDG_CACHE_HOME must be an absolute path')
    root = cache / 'qubit/rs-infra-style-review'
    latest = root / 'latest'
    try:
        revision, ref = git('ls-remote', '--exit-code', REPOSITORY, MAIN).split()
    except (OSError, RuntimeError, subprocess.TimeoutExpired):
        if not allow_offline or not latest.is_file():
            raise
        revision, ref = latest.read_text().strip(), MAIN
    if ref != MAIN or not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise ValueError('invalid rs-infra-style main revision')
    checkout = root / revision
    if checkout.is_dir():
        if not complete(checkout, revision):
            raise RuntimeError(f'invalid runtime cache at {checkout}; move it aside and retry')
        return checkout

    root.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.download-', dir=root) as stage:
        candidate = Path(stage) / 'checkout'
        git('init', '--quiet', str(candidate))
        git('fetch', '--quiet', '--no-tags', '--depth=1', REPOSITORY, revision, cwd=candidate)
        git('checkout', '--quiet', '--detach', 'FETCH_HEAD', cwd=candidate)
        if not complete(candidate, revision):
            raise RuntimeError(f'rs-infra-style main@{revision} does not contain a complete review checkout')
        try:
            candidate.rename(checkout)
        except OSError:
            if not checkout.is_dir() or not complete(checkout, revision):
                raise
        pointer = Path(stage) / 'latest'
        pointer.write_text(revision + '\n')
        pointer.replace(latest)
    return checkout


def main(command, args):
    if command not in COMMANDS and command != 'root':
        raise ValueError(f'unknown bootstrap command: {command}')
    if command in ('cli', 'project-cli') and sys.version_info < (3, 11):
        raise RuntimeError('Python 3.11 or later is required for Rust style review')
    checkout = current_checkout(
        allow_offline=command == 'standard' and '--development' in args and '--refresh' not in args,
    )
    if command == 'root':
        print(checkout)
        return

    env = os.environ.copy()
    env['PYTHONDONTWRITEBYTECODE'] = '1'
    if command == 'project-cli':
        env['RUST_STYLE_REVIEW_DEFAULT_ROOT'], *args = args
    interpreter = 'bash' if command == 'check' else sys.executable
    os.execvpe(interpreter, [interpreter, str(checkout / COMMANDS[command]), *args], env)


if __name__ == '__main__':
    try:
        main(sys.argv[1], sys.argv[2:])
    except (IndexError, OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
        sys.exit(f'rs-infra-style bootstrap: {error}')
