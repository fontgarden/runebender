#!/usr/bin/env python3
"""Prepare a browser-only manifest patch for the pinned Xilem adapter.

The adapter crate `xilem_masonry` is copied from the exact git revision the desktop
build uses, and its manifest is rewritten so it carries no unconditional multi-thread
Tokio runtime, which cannot compile for WebAssembly. Its Rust source is unchanged.
"""
import argparse
import copy
import io
import json
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile
from textwrap import indent


def check_browser_pins(root, url, rev, *, update_pins=False):
    """Validate both manifests before writing anything, unless updates are explicit."""
    updates = []
    errors = []
    for relative in ('web/Cargo.toml', 'web/compat/Cargo.toml'):
        manifest = root / relative
        text = manifest.read_text()
        document = tomllib.loads(text)
        dependency = document.get('dependencies', {}).get('masonry')
        if isinstance(dependency, dict) and (
            dependency.get('git') == url and dependency.get('rev') == rev
        ):
            continue
        expected = f'masonry git = "{url}", rev = "{rev}"'
        if not update_pins:
            errors.append(f'{relative}: expected {expected}; found {dependency!r}')
            continue

        # Preserve comments and all unrelated manifest text.
        # TOML parsing, not the substitution, determines whether this is a valid update.
        updated, count = re.subn(
            r'^masonry = \{ git = "[^"]+", rev = "[0-9a-f]+"',
            lambda _: f'masonry = {{ git = "{url}", rev = "{rev}"',
            text,
            flags=re.MULTILINE,
        )
        expected_document = copy.deepcopy(document)
        if isinstance(dependency, dict):
            expected_document['dependencies']['masonry'].update(git=url, rev=rev)
        if count != 1 or tomllib.loads(updated) != expected_document:
            errors.append(
                f'{relative}: cannot safely update this dependency layout; '
                f'set [dependencies] {expected} manually'
            )
            continue
        updates.append((manifest, updated))

    if errors:
        hint = (
            'No browser manifests were changed. After intentionally changing the desktop pin, '
            'run `python3 web/prepare.py --update-pins`, then refresh web/Cargo.lock '
            'as described in web/README.md.'
        )
        raise ValueError('\n'.join(errors + [hint]))
    for manifest, updated in updates:
        manifest.write_text(updated)
        print(f'Pinned {manifest.relative_to(root)} to {url}@{rev[:8]}', file=sys.stderr)


def prepare_styles(root):
    """Resolve colors before the editor starts and check static install metadata."""
    web = root / 'web'
    shell = tomllib.loads((root / 'assets/data/output-colors.toml').read_text())['shell']
    manifest = json.loads((web / 'manifest.webmanifest').read_text())
    if (manifest['background_color'] != shell['LOADING']
            or manifest['theme_color'] != shell['CHROME']
            or f'name="theme-color" content="{shell["CHROME"]}"' not in (web / 'index.html').read_text()):
        raise ValueError('Sync web install metadata with [shell] in assets/data/output-colors.toml')
    variables = ''.join(f'  --shell-{key.lower()}: {shell[key]};\n' for key in ('PAGE', 'TEXT', 'LOADING'))
    styles = (web / 'runtime/editor.css').read_text()
    (web / 'pkg').mkdir(exist_ok=True)
    (web / 'pkg/editor.css').write_text(':root {\n' + variables + '}\n' + styles)


def prepare_demo(root):
    """Pack and deflate the pinned source tree into a single solid archive for the browser demo."""
    source = root
    for part in ('assets', 'font-sources', 'variable-fonts', 'VirtuaGrotesk'):
        source /= part
        if source.is_symlink():
            raise ValueError(f'Demo source contains a symlink: {source.relative_to(root)}')
    entries = []
    payload = bytearray()
    for path in sorted(source.rglob('*')):
        relative = path.relative_to(source)
        if path.is_symlink():
            raise ValueError(f'Demo source contains a symlink: {relative}')
        if any(part.startswith('.') for part in relative.parts) or not path.is_file():
            continue
        content = path.read_bytes()
        entries.append([relative.as_posix(), len(payload), len(content)])
        payload.extend(content)
    manifest = json.dumps(entries, separators=(',', ':')).encode()
    raw_bundle = len(manifest).to_bytes(4, 'little') + manifest + payload
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, 'w', compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        info = zipfile.ZipInfo('demo.bundle', date_time=(1980, 1, 1, 0, 0, 0))
        info.compress_type = zipfile.ZIP_DEFLATED
        info.external_attr = 0o644 << 16
        archive.writestr(info, raw_bundle, compress_type=zipfile.ZIP_DEFLATED, compresslevel=9)
    bundle = buffer.getvalue()
    target = root / 'web/target/demo.bundle'
    target.parent.mkdir(parents=True, exist_ok=True)
    if not target.exists() or target.read_bytes() != bundle:
        target.write_bytes(bundle)


def prepare_test_site(web):
    """Stage a test-only page using the existing production Wasm build."""
    if not (web / 'pkg/runebender_browser.js').is_file():
        raise ValueError('Build the browser editor with ./web/build.sh first')
    marker = '  // Test hook insertion point for prepare.py --test-site.\n'
    app = (web / 'app.js').read_text()
    if app.count(marker) != 1:
        raise ValueError('Expected one test hook insertion point in web/app.js')
    hooks = indent((web / 'tests/test-hooks.js').read_text(), '  ')
    site = web / 'target/test-site'
    site.mkdir(parents=True, exist_ok=True)
    for name in ('index.html', 'manifest.webmanifest'):
        shutil.copyfile(web / name, site / name)
    for name in ('pkg', 'icons', 'licenses'):
        link = site / name
        if not link.is_symlink():
            link.symlink_to(pathlib.Path('../..') / name, target_is_directory=True)
    (site / 'app.js').write_text(app.replace(marker, hooks))


def toml_value(value):
    if isinstance(value, str):
        return json.dumps(value, ensure_ascii=False)
    if isinstance(value, bool):
        return 'true' if value else 'false'
    if isinstance(value, list):
        return '[' + ', '.join(map(toml_value, value)) + ']'
    if isinstance(value, dict):
        return '{ ' + ', '.join(f'{key} = {toml_value(item)}' for key, item in value.items()) + ' }'
    raise ValueError(f'Unsupported adapter manifest value: {value!r}')


def browser_adapter_manifest(upstream, workspace, url, rev):
    """Resolve the adapter's inherited fields and select its single-thread runtime."""
    package = {
        key: workspace['package'][key] if value == {'workspace': True} else value
        for key, value in upstream['package'].items() if key != 'metadata'
    }
    package['publish'] = False
    features = {**upstream.get('features', {}), 'default': []}
    dependencies = {}
    for name, dep in upstream['dependencies'].items():
        if isinstance(dep, dict) and dep.get('workspace'):
            inherited = workspace['dependencies'][name]
            if isinstance(inherited, str):
                inherited = {'version': inherited}
            opts = {key: value for key, value in dep.items() if key != 'workspace'}
            if 'features' in opts:
                opts['features'] = list(dict.fromkeys(inherited.get('features', []) + opts['features']))
            dep = {**inherited, **opts}
        if isinstance(dep, dict) and 'path' in dep:
            dep = {key: value for key, value in dep.items() if key != 'path'}
            dep.update(git=url, rev=rev)
        if name == 'tokio':
            if not isinstance(dep, dict) or 'rt-multi-thread' not in dep.get('features', []):
                raise ValueError('The pinned adapter no longer declares the expected Tokio runtime')
            dep = {**dep, 'features': [feature for feature in dep['features'] if feature != 'rt-multi-thread']}
        dependencies[name] = dep
    return '\n\n'.join(
        '\n'.join([f'[{name}]', *(f'{key} = {toml_value(value)}' for key, value in entries.items())])
        for name, entries in [('package', package), ('features', features), ('dependencies', dependencies),
                              ('lints.rust', {'unsafe_code': 'forbid'})]
    ) + '\n'


def stage_adapter(source, dest, url, rev):
    """Publish a fresh adapter tree, keeping the old tree if staging fails."""
    upstream = tomllib.loads((source / 'Cargo.toml').read_text())
    workspace = tomllib.loads((source.parent / 'Cargo.toml').read_text())['workspace']
    manifest = browser_adapter_manifest(upstream, workspace, url, rev)
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='.xilem-stage-', dir=dest.parent) as temporary:
        stage = pathlib.Path(temporary) / 'staged'
        previous = pathlib.Path(temporary) / 'previous'
        shutil.copytree(source, stage)
        (stage / 'Cargo.toml').write_text(manifest)
        if dest.exists() or dest.is_symlink():
            dest.rename(previous)
        try:
            stage.rename(dest)
        except OSError:
            if previous.exists() or previous.is_symlink():
                previous.rename(dest)
            raise
    return tomllib.loads(manifest)['package']['version']


def prepare(root, *, update_pins=False):
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--locked', '--format-version', '1'], cwd=root
    ))
    pkg = next(p for p in metadata['packages'] if p['name'] == 'xilem_masonry')
    match = re.fullmatch(
        r'git\+(?P<url>[^?]+)\?rev=(?P<rev>[0-9a-f]+)#(?P<commit>[0-9a-f]+)',
        pkg['source'] or '',
    )
    if not match:
        raise ValueError(
            f"xilem_masonry must come from a pinned git revision, not {pkg['source']!r}"
        )
    url, rev = match['url'], match['rev']
    check_browser_pins(root, url, rev, update_pins=update_pins)
    source = pathlib.Path(pkg['manifest_path']).parent
    dest = root / 'web/target/xilem_masonry'
    version = stage_adapter(source, dest, url, rev)
    prepare_demo(root)
    prepare_styles(root)
    print(
        f'Prepared pinned Xilem widget adapter {version} from {url}@{rev[:8]} '
        'with a single-thread browser runtime'
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        '--update-pins',
        action='store_true',
        help='explicitly synchronize tracked browser manifests with the desktop Xilem pin',
    )
    mode.add_argument('--test-site', action='store_true', help='stage a Playwright site with file test hooks')
    args = parser.parse_args()
    root = pathlib.Path(__file__).resolve().parent.parent
    try:
        if args.test_site:
            prepare_test_site(root / 'web')
        else:
            prepare(root, update_pins=args.update_pins)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'prepare.py: {error}\n')


if __name__ == '__main__':
    main()
