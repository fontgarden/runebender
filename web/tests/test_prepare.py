# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Preparation checks use temporary files and never invoke Cargo."""

import pathlib
import tempfile
import tomllib
import unittest
import zipfile

from prepare import check_browser_pins, prepare_demo, prepare_styles, prepare_test_site, stage_adapter


URL = 'https://github.com/eliheuer/xilem'
REV = 'a' * 40
OLD_REV = 'b' * 40


def manifest(url=URL, rev=REV):
    return (
        '# Preserve this comment.\n'
        '[package]\nname = "fixture"\nversion = "0.1.0"\n'
        '[dependencies]\n'
        f'masonry = {{ git = "{url}", rev = "{rev}", default-features = false }}\n'
        'unrelated = "1"\n'
    )


class BrowserThemeTest(unittest.TestCase):
    def test_styles_use_shared_shell_colors(self):
        root = pathlib.Path(__file__).resolve().parents[2]
        with tempfile.TemporaryDirectory() as directory:
            dest = pathlib.Path(directory)
            for path in ('assets/data/output-colors.toml', 'web/runtime/editor.css',
                         'web/index.html', 'web/manifest.webmanifest'):
                (dest / path).parent.mkdir(parents=True, exist_ok=True)
                (dest / path).write_bytes((root / path).read_bytes())
            prepare_styles(dest)
            styles = (dest / 'web/pkg/editor.css').read_text()
            shell = tomllib.loads((dest / 'assets/data/output-colors.toml').read_text())['shell']
            for key in ('PAGE', 'TEXT', 'LOADING'):
                self.assertIn(f'--shell-{key.lower()}: {shell[key]};', styles)
                self.assertIn(f'var(--shell-{key.lower()})', styles)

    def test_host_colors_are_themed(self):
        web = pathlib.Path(__file__).resolve().parents[1]
        for source in [web / 'index.html', web / 'app.js', *(web / 'runtime').rglob('*')]:
            if source.suffix in ('.html', '.css', '.js'):
                # The static theme-color meta tag is checked by prepare_styles.
                text = source.read_text().replace('name="theme-color" content="#', '')
                self.assertNotRegex(text, r'(?i)#[a-f0-9]{3,8}\b|\b(?:rgba?|hsla?|oklch)\(', str(source))


class BrowserPinsTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.paths = [
            self.root / 'web/Cargo.toml',
            self.root / 'web/compat/Cargo.toml',
        ]
        for path in self.paths:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(manifest())

    def contents(self):
        return [path.read_bytes() for path in self.paths]

    def test_matching_pins_leave_manifests_untouched(self):
        before = self.contents()
        timestamps = [path.stat().st_mtime_ns for path in self.paths]
        check_browser_pins(self.root, URL, REV)
        self.assertEqual(self.contents(), before)
        self.assertEqual([path.stat().st_mtime_ns for path in self.paths], timestamps)

    def test_mismatched_revision_reports_both_manifests_without_writes(self):
        for path in self.paths:
            path.write_text(manifest(rev=OLD_REV))
        before = self.contents()
        with self.assertRaises(ValueError) as error:
            check_browser_pins(self.root, URL, REV)
        self.assertEqual(self.contents(), before)
        for expected in ('web/Cargo.toml', 'web/compat/Cargo.toml', REV, '--update-pins'):
            self.assertIn(expected, str(error.exception))

    def test_mismatched_url_is_rejected(self):
        self.paths[1].write_text(manifest(url='https://example.com/other'))
        before = self.contents()
        with self.assertRaisesRegex(ValueError, 'web/compat/Cargo.toml'):
            check_browser_pins(self.root, URL, REV)
        self.assertEqual(self.contents(), before)

    def test_missing_dependency_is_rejected(self):
        self.paths[1].write_text('[dependencies]\nunrelated = "1"\n')
        before = self.contents()
        with self.assertRaisesRegex(ValueError, 'found None'):
            check_browser_pins(self.root, URL, REV)
        self.assertEqual(self.contents(), before)

    def test_explicit_update_changes_only_pins(self):
        for path in self.paths:
            path.write_text(manifest(url='https://example.com/old', rev=OLD_REV))
        check_browser_pins(self.root, URL, REV, update_pins=True)
        for path in self.paths:
            self.assertEqual(path.read_text(), manifest())
            dependency = tomllib.loads(path.read_text())['dependencies']['masonry']
            self.assertEqual(dependency, {'git': URL, 'rev': REV, 'default-features': False})
        before = self.contents()
        timestamps = [path.stat().st_mtime_ns for path in self.paths]
        check_browser_pins(self.root, URL, REV, update_pins=True)
        self.assertEqual(self.contents(), before)
        self.assertEqual([path.stat().st_mtime_ns for path in self.paths], timestamps)

    def test_valid_alternative_layout_uses_toml_validation(self):
        self.paths[1].write_text(
            f"[dependencies.masonry]\nrev = '{REV}'\ngit = '{URL}'\n"
        )
        before = self.contents()
        check_browser_pins(self.root, URL, REV)
        self.assertEqual(self.contents(), before)

    def test_unsupported_update_layout_does_not_partially_write(self):
        self.paths[0].write_text(manifest(rev=OLD_REV))
        self.paths[1].write_text(
            f"[dependencies.masonry]\nrev = '{OLD_REV}'\ngit = '{URL}'\n"
        )
        before = self.contents()
        with self.assertRaisesRegex(ValueError, 'set .* manually'):
            check_browser_pins(self.root, URL, REV, update_pins=True)
        self.assertEqual(self.contents(), before)


class BrowserAdapterTest(unittest.TestCase):
    def test_fresh_staging_preserves_upstream_versions_features_and_source(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            source = root / 'upstream/xilem_masonry'
            dest = root / 'target/xilem_masonry'
            source.mkdir(parents=True)
            dest.mkdir(parents=True)
            (source.parent / 'Cargo.toml').write_text(
                '[workspace.package]\nversion = "0.8.0"\nedition = "2024"\n'
                '[workspace.dependencies]\n'
                'masonry = { version = "0.8", path = "masonry", default-features = false }\n'
                'tracing = { version = "0.2", default-features = false, features = ["std"] }\n'
            )
            original = (
                '[package]\nname = "xilem_masonry"\nversion.workspace = true\nedition.workspace = true\n'
                '[features]\ndefault = ["masonry/default"]\n'
                '[dependencies]\nmasonry.workspace = true\n'
                'tracing = { workspace = true, features = ["log"] }\n'
                'tokio = { version = "1.81", features = ["rt", "rt-multi-thread", "time", "sync"] }\n'
            )
            (source / 'Cargo.toml').write_text(original)
            (source / 'lib.rs').write_text('pub struct Upstream;')
            (dest / 'stale.rs').write_text('not in the pin')

            self.assertEqual(stage_adapter(source, dest, URL, REV), '0.8.0')
            self.assertEqual((source / 'Cargo.toml').read_text(), original)
            self.assertEqual((dest / 'lib.rs').read_text(), 'pub struct Upstream;')
            self.assertFalse((dest / 'stale.rs').exists())
            adapted = tomllib.loads((dest / 'Cargo.toml').read_text())
            self.assertEqual(adapted['lints']['rust']['unsafe_code'], 'forbid')
            self.assertEqual(adapted['features']['default'], [])
            self.assertEqual(adapted['dependencies'], {
                'masonry': {'version': '0.8', 'default-features': False, 'git': URL, 'rev': REV},
                'tracing': {'version': '0.2', 'default-features': False, 'features': ['std', 'log']},
                'tokio': {'version': '1.81', 'features': ['rt', 'time', 'sync']},
            })


class BrowserDemoTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = pathlib.Path(temporary.name)
        self.source = self.root / 'assets/font-sources/variable-fonts/VirtuaGrotesk'
        self.source.mkdir(parents=True)
        self.target = self.root / 'web/target/demo.bundle'
        self.target.parent.mkdir(parents=True)
        self.target.write_bytes(b'previous bundle')

    def test_symlinks_leave_previous_bundle_untouched(self):
        original = self.root / 'fixture'
        original.write_bytes(b'fixture bytes')
        for name, destination, directory in (
            ('file-link', original, False),
            ('directory-link', self.root, True),
            ('.broken-link', self.root / 'missing', False),
        ):
            with self.subTest(name=name):
                link = self.source / name
                link.symlink_to(destination, target_is_directory=directory)
                with self.assertRaisesRegex(ValueError, f'Demo source contains a symlink: {name}'):
                    prepare_demo(self.root)
                self.assertEqual(self.target.read_bytes(), b'previous bundle')
                link.unlink()

    def test_symlinked_demo_root_is_rejected(self):
        self.source.rename(self.root / 'fixture')
        self.source.symlink_to(self.root / 'fixture', target_is_directory=True)
        with self.assertRaisesRegex(ValueError, 'Demo source contains a symlink: .*/VirtuaGrotesk'):
            prepare_demo(self.root)

    def test_demo_bundle_is_deterministic_deflated_zip(self):
        nested = self.source / 'Font.ufo'
        nested.mkdir()
        (nested / 'fontinfo.plist').write_bytes(b'<plist>' * 200)
        (self.source / '.DS_Store').write_bytes(b'ignored')
        prepare_demo(self.root)
        first = self.target.read_bytes()
        prepare_demo(self.root)
        self.assertEqual(self.target.read_bytes(), first)
        with zipfile.ZipFile(self.target) as archive:
            self.assertEqual(archive.namelist(), ['demo.bundle'])
            info = archive.getinfo('demo.bundle')
            self.assertEqual(info.compress_type, zipfile.ZIP_DEFLATED)
            raw = archive.read(info)
        manifest_len = int.from_bytes(raw[:4], 'little')
        self.assertIn(b'Font.ufo/fontinfo.plist', raw[4:4 + manifest_len])
        self.assertEqual(raw[4 + manifest_len:], b'<plist>' * 200)


class BrowserTestSiteTest(unittest.TestCase):
    def test_hooks_are_staged_only_in_the_test_site(self):
        with tempfile.TemporaryDirectory() as temporary:
            web = pathlib.Path(temporary)
            (web / 'pkg').mkdir()
            (web / 'pkg/runebender_browser.js').touch()
            (web / 'icons').mkdir()
            (web / 'licenses').mkdir()
            (web / 'index.html').write_text('<script type="module" src="./app.js"></script>')
            (web / 'manifest.webmanifest').write_text('{}')
            production = 'start();\n  // Test hook insertion point for prepare.py --test-site.\n'
            (web / 'app.js').write_text(production)
            (web / 'tests').mkdir()
            (web / 'tests/test-hooks.js').write_text('addHooks();\n')

            prepare_test_site(web)
            prepare_test_site(web)
            self.assertEqual((web / 'app.js').read_text(), production)
            site = web / 'target/test-site'
            self.assertEqual((site / 'app.js').read_text(), 'start();\n  addHooks();\n')
            self.assertEqual((site / 'index.html').read_text(), (web / 'index.html').read_text())
            self.assertEqual((site / 'pkg').resolve(), (web / 'pkg').resolve())


if __name__ == '__main__':
    unittest.main()
