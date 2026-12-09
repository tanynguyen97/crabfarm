"""Conservative CI selection: only known prose/static-site changes skip builds."""
import argparse
import os
import pathlib
import subprocess

# These documents have executable examples covered by cf27_docs.
TESTED_DOCS = {'docs/GETTING-STARTED.md', 'website/guide.html'}


def needs_code_checks(paths):
    paths = list(paths)
    return not paths or any(
        path in TESTED_DOCS or not (
            (path.startswith('docs/') and path.endswith('.md'))
            or path.startswith('website/')
            or path in {'README.md', 'CHANGELOG.md', 'LICENSE', 'AGENTS.md'}
        ) for path in paths
    )


def changed_paths(base):
    output = subprocess.check_output(
        ['git', 'diff', '--no-renames', '--name-only', '-z', base, 'HEAD'], timeout=30)
    return [path.decode('utf-8', errors='surrogateescape') for path in output.split(b'\0') if path]


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', default='')
    args = parser.parse_args()
    # Main pushes always run the full gate, including release commits.
    code = not args.base or needs_code_checks(changed_paths(args.base))
    with pathlib.Path(os.environ['GITHUB_OUTPUT']).open('a', encoding='utf-8') as output:
        output.write(f'code={str(code).lower()}\n')
