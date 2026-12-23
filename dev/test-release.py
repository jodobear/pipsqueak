"""Release acceptance: fail invalid candidates before Cargo or any write."""
import importlib.util
import sys
import hashlib
import tarfile
import json
import os
import subprocess
import textwrap
from pathlib import Path
import tempfile
import tomllib
import shutil
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location('release', Path(__file__).resolve().with_name('release.py'))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def notes(self, version, text=None, manifest_version=None):
        return release.release_notes(
            {'package': {'version': manifest_version or version}},
            text if text is not None else f'## [Unreleased]\n\n## [{version}]\nShipped read workflow; writes unsupported.\n', version)

    def test_normal_and_prerelease_notes(self):
        for version in ['0.1.0', '0.9.0-alpha.1', '1.0.0-rc.0', '1.0.0', '2.0.0-beta.2']:
            self.assertEqual(self.notes(version), 'Shipped read workflow; writes unsupported.\n')

    def test_reject_invalid_versions(self):
        for version in ['v0.1.0', '01.0.0', '0.1', '0.1.0-alpha.01', '0.1.0+build', '../tag', '0.1.0\n']:
            with self.subTest(version=version), self.assertRaises(ValueError):
                self.notes(version)

    def test_version_mismatch(self):
        with self.assertRaisesRegex(ValueError, 'Cargo.toml'):
            self.notes('0.2.0', manifest_version='0.1.0')

    def test_missing_duplicate_or_empty_notes(self):
        for text in ['## [Unreleased]\nNext work\n', '## [0.1.0]\n', '## [0.1.0]\nTODO\n',
                     '## [0.1.0]\nOne\n## [0.1.0]\nTwo\n']:
            with self.subTest(text=text), self.assertRaises(ValueError):
                self.notes('0.1.0', text)

    def test_notes_exclude_previous_release(self):
        self.assertEqual(self.notes('0.2.0', '## [0.2.0]\nNew\n\n## [0.1.0]\nOld\n'), 'New\n')

    def test_dirty_checkout_rejected_before_artifacts(self):
        manifest = '[package]\nname="applecider"\nversion="0.1.0"\n'
        with tempfile.TemporaryDirectory() as scratch:
            output = Path(scratch) / 'output'
            def content(path, *args, **kwargs):
                return manifest if path.name == 'Cargo.toml' else '## [0.1.0]\nRead support\n'
            with patch.object(Path, 'read_text', content), patch.object(release, 'run', return_value=' M src/lib.rs') as run:
                with self.assertRaisesRegex(ValueError, 'clean checkout'):
                    release.prepare('0.1.0', output)
                run.assert_called_once_with('git', 'status', '--porcelain')
            self.assertFalse(output.exists())


class CompilerEnvironmentChecks(unittest.TestCase):
    def check_compiler_wrapper_preserves_flags_and_explicit_wrapper(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            values = {'HOME': str(root), 'CARGO_HOME': str(root / 'cargo'),
                      'PATH': str(root) + os.pathsep + os.defpath,
                      'RUSTFLAGS': '--cfg global_flag',
                      'CARGO_ENCODED_RUSTFLAGS': '--cfg\x1fencoded_flag',
                      'RUSTC_WORKSPACE_WRAPPER': 'workspace-wrapper',
                      'CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS': '--cfg target_flag'}
            original = root / 'caller-wrapper'
            dispatch = root / 'dispatch'
            dispatch.write_text('#!' + sys.executable + '\nimport os, sys\n'
                                'os.environ["CALLER_WRAPPER_SEEN"] = "yes" if os.path.basename(sys.argv[0]) == "caller-wrapper" else "wrong dispatch"\n'
                                'os.execvpe(sys.argv[1], sys.argv[1:], os.environ)\n')
            original.symlink_to(dispatch.name)
            original.chmod(0o700)
            child = root / 'dependency'
            child.mkdir()
            for mode in ('none', 'absolute', 'relative', 'bare'):
                scratch = root / mode
                scratch.mkdir()
                wrappers = {'absolute': str(original), 'relative': './caller-wrapper',
                            'bare': 'caller-wrapper'}
                env = dict(values, **({'RUSTC_WRAPPER': wrappers[mode]} if mode != 'none' else {}))
                with patch.dict(os.environ, env, clear=True), patch.object(Path, 'cwd', return_value=root):
                    child_env = release.compiler_environment(scratch)
                for key, value in values.items():
                    self.assertEqual(child_env[key], value)
                source = 'import os,sys,json;print(json.dumps([sys.argv[1:],os.environ.get("CALLER_WRAPPER_SEEN")]))'
                output = subprocess.check_output([child_env['RUSTC_WRAPPER'], sys.executable,
                                                  '-c', source, '--cfg', 'resolved_flag'],
                                                 cwd=child, env=child_env, text=True)
                arguments, seen = json.loads(output)
                self.assertEqual(arguments[:2], ['--cfg', 'resolved_flag'])
                self.assertEqual(seen, 'yes' if mode != 'none' else None)
                self.assertEqual(len(arguments[2:]), 6)
                self.assertTrue(all(item.startswith('--remap-path-prefix=') for item in arguments[2:]))

    def check_implicit_wrapper_and_config_include_refused_before_output(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            config = root / '.cargo/config.toml'
            config.parent.mkdir()
            output = root / 'output'
            for content in ('include = "other.toml"\n', '[build]\nrustc-wrapper = "private-wrapper"\n'):
                config.write_text(content)
                with patch.dict(os.environ, {'CARGO_HOME': str(root / '.cargo')}, clear=True), \
                     patch.object(Path, 'cwd', return_value=root), \
                     patch.object(release, 'validate', return_value=({}, '')), \
                     patch.object(release, 'run') as command:
                    expected = 'config includes' if content.startswith('include') else 'Set RUSTC_WRAPPER explicitly'
                    with self.assertRaisesRegex(ValueError, expected):
                        release.prepare('0.1.0', output)
                    command.assert_not_called()
                    self.assertFalse(output.exists())


class PublishTests(unittest.TestCase):
    def validate(self, conclusion='success', workflow='.github/workflows/release.yml', tag_sha='a' * 40, tag_type='tag'):
        workflow_file = Path(__file__).resolve().parent.parent / '.github/workflows/publish.yml'
        source = workflow_file.read_text().split("<<'PYVERIFY'\n", 1)[1].split('          PYVERIFY', 1)[0]
        source = textwrap.dedent(source)
        run = dict(conclusion=conclusion, path=workflow, event='workflow_dispatch', head_sha='a' * 40)
        with patch.dict(os.environ, {'RELEASE_VERSION': '0.1.0', 'CANDIDATE_RUN': '42', 'GITHUB_REPOSITORY': 'owner/repo'}), \
             patch.object(subprocess, 'check_output', side_effect=[json.dumps(run), tag_type, tag_sha]), \
             patch.object(subprocess, 'run') as checkout:
            exec(compile(source, str(workflow_file), 'exec'), {})
            checkout.assert_called_once_with(['git', 'checkout', '--detach', 'a' * 40], check=True)

    def test_matching_successful_candidate(self):
        self.validate()

    def test_failed_or_wrong_workflow_rejected(self):
        for kwargs in [dict(conclusion='failure'), dict(workflow='.github/workflows/checks.yml')]:
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(SystemExit, 'successful Release candidate'):
                self.validate(**kwargs)

    def test_moved_or_lightweight_tag_rejected(self):
        for kwargs in [dict(tag_sha='b' * 40), dict(tag_type='commit')]:
            with self.subTest(kwargs=kwargs), self.assertRaisesRegex(SystemExit, 'Annotated tag'):
                self.validate(**kwargs)


class PreparationTests(unittest.TestCase):
    """Exercise preparation with real files/archives; stub compiler/network boundaries."""
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.previous = Path.cwd()
        os.chdir(self.root)
        self.addCleanup(os.chdir, self.previous)
        self.package = tomllib.loads((Path(spec.origin).resolve().parent.parent / 'Cargo.toml').read_text())['package']['name']
        self.host = 'x86_64-unknown-linux-gnu'
        self.commands = []
        (self.root / 'Cargo.toml').write_text(
            f'[package]\nname="{self.package}"\nversion="0.1.0"\n'
            '[dependencies]\napplecider={rev="' + 'a' * 40 + '"}\n')
        (self.root / 'CHANGELOG.md').write_text('## [0.1.0]\nRead workflow; writes unsupported.\n')
        if self.package == 'applecider':
            (self.root / 'Cargo.toml').write_text('[package]\nname="applecider"\nversion="0.1.0"\n')
        (self.root / 'Cargo.lock').write_text('locked fixture\n')
        self.runner = patch.object(release, 'run', side_effect=self.command)
        self.runner.start()
        self.addCleanup(self.runner.stop)

    def command(self, *args, **kwargs):
        self.commands.append(args)
        if args[:2] == ('git', 'status'):
            return ''
        if args[:2] == ('git', 'rev-parse'):
            return 'b' * 40
        if args == ('rustc', '-Vv'):
            return f'rustc fixture\nhost: {self.host}\n'
        if args[:2] == ('cargo', 'metadata'):
            return json.dumps({'packages': [{'name': self.package, 'targets': [{'name': self.package, 'kind': ['bin']}]}]})
        if args[:2] == ('cargo', 'package'):
            target = Path(args[args.index('--target-dir') + 1])
            fixture = target / 'fixture'
            (fixture / 'src').mkdir(parents=True)
            (fixture / 'Cargo.toml').write_bytes((self.root / 'Cargo.toml').read_bytes())
            (fixture / 'src/lib.rs').write_text('pub struct Fixture;\n')
            archive = target / 'package' / 'applecider-0.1.0.crate'
            archive.parent.mkdir()
            with tarfile.open(archive, 'w:gz') as stream:
                stream.add(fixture, arcname='applecider-0.1.0')
            return ''
        if args[:2] in [('cargo', 'test'), ('cargo', 'check')]:
            self.assertTrue(Path(args[args.index('--manifest-path') + 1]).is_file())
            return 'test result: ok. 1 passed\n'
        if args[:2] == ('cargo', 'build'):
            target = Path(args[args.index('--target-dir') + 1])
            # Model Cargo's actual output layout, both before and after explicit --target.
            if '--target' in args:
                target /= args[args.index('--target') + 1]
            binary = target / 'release' / self.package
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b'fixture binary\n')
            binary.chmod(0o755)
            return ''
        if args[:2] == ('git', 'archive'):
            with tarfile.open(args[args.index('-o') + 1], 'w:gz') as stream:
                stream.add(self.root / 'Cargo.toml', arcname=self.package + '-0.1.0/Cargo.toml')
            return ''
        raise AssertionError(args)

    def test_successful_preparation_artifacts_and_checksums(self):
        compiler = CompilerEnvironmentChecks()
        compiler.check_compiler_wrapper_preserves_flags_and_explicit_wrapper()
        compiler.check_implicit_wrapper_and_config_include_refused_before_output()
        output = self.root / 'out'
        release.prepare('0.1.0', output)
        identity = json.loads((output / 'release.json').read_text())
        self.assertEqual(identity['commit'], 'b' * 40)
        self.assertEqual(identity['version'], '0.1.0')
        self.assertEqual(identity['sdk_commit'], ('b' if self.package == 'applecider' else 'a') * 40)
        self.assertEqual(identity['lock_sha256'], hashlib.sha256((self.root / 'Cargo.lock').read_bytes()).hexdigest())
        self.assertEqual((output / 'notes.md').read_text(), 'Read workflow; writes unsupported.\n')
        sums = dict(line.split('  ', 1)[::-1] for line in (output / 'SHA256SUMS').read_text().splitlines())
        self.assertEqual(set(sums), {p.name for p in output.iterdir()} - {'SHA256SUMS'})
        for name, digest in sums.items():
            self.assertEqual(hashlib.sha256((output / name).read_bytes()).hexdigest(), digest)
        if self.package == 'applecider':
            with tarfile.open(output / 'applecider-0.1.0.crate') as stream:
                self.assertIn('applecider-0.1.0/src/lib.rs', stream.getnames())
            self.assertEqual(sum(c[:2] == ('cargo', 'test') for c in self.commands), 2)
            self.assertTrue(any(c[:2] == ('cargo', 'check') for c in self.commands))
        else:
            with tarfile.open(output / f'{self.package}-0.1.0-{self.host}.tar.gz') as stream:
                self.assertEqual(stream.extractfile(self.package).read(), b'fixture binary\n')
                self.assertEqual(stream.getmember(self.package).mode & 0o111, 0o111)
                member = stream.getmember(self.package)
                self.assertEqual((member.uid, member.gid, member.uname, member.gname), (0, 0, '', ''))
            self.assertTrue((output / f'{self.package}-0.1.0-source.tar.gz').is_file())
            build = next(c for c in self.commands if c[:2] == ('cargo', 'build'))
            self.assertIn('--target', build)
            self.assertEqual(identity['target'], self.host)

    def test_unsupported_client_host_rejected_before_artifacts_or_build(self):
        if self.package == 'applecider':
            self.skipTest('Library distributes source, without a binary target restriction')
        for self.host in ['aarch64-apple-darwin', 'aarch64-unknown-linux-gnu', 'x86_64-unknown-linux-musl']:
            with self.subTest(host=self.host):
                output = self.root / self.host
                with self.assertRaisesRegex(ValueError, 'x86_64-unknown-linux-gnu'):
                    release.prepare('0.1.0', output)
                self.assertFalse(output.exists())
        self.assertFalse(any(c[0] == 'cargo' for c in self.commands))

    def test_identity_survives_renamed_checkout(self):
        copied = self.root / 'rustic-applesauce-renamed' / 'dev'
        copied.mkdir(parents=True)
        shutil.copyfile(spec.origin, copied / 'release.py')
        shutil.copyfile(Path(spec.origin).with_name('test-release.py'), copied / 'test-release.py')
        (copied.parent / 'Cargo.toml').write_text(
            '[package]\nname="applecider-timeline"\nversion="0.1.0"\n')
        result = subprocess.run(
            [sys.executable, '-B', str(copied / 'test-release.py'),
             'PreparationTests.test_successful_preparation_artifacts_and_checksums'],
            text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn('Ran 1 test', result.stdout)
        identities = [json.loads(line) for line in result.stdout.splitlines() if line.startswith('{')]
        self.assertEqual([item['package'] for item in identities], ['applecider-timeline'])

    def test_preflight_validates_without_compiler_or_output(self):
        manifest, notes = release.validate('0.1.0')
        self.assertEqual(manifest['package']['name'], self.package)
        self.assertTrue(notes.strip())
        self.assertEqual(self.commands, [('git', 'status', '--porcelain')])
        self.assertEqual({p.name for p in self.root.iterdir()}, {'Cargo.toml', 'Cargo.lock', 'CHANGELOG.md'})

    def test_validation_failure_runs_no_build_and_writes_nothing(self):
        (self.root / 'CHANGELOG.md').write_text('## [Unreleased]\n')
        with self.assertRaises(ValueError):
            release.prepare('0.1.0', self.root / 'out')
        self.assertFalse((self.root / 'out').exists())
        self.assertFalse(self.commands)


class CargoPreparationTests(unittest.TestCase):
    """Run the CLI against tiny committed crates, local Git SDK, and real Cargo."""
    def test_real_cargo_preparation_and_preflight(self):
        helper = Path(spec.origin).resolve()
        library = tomllib.loads((helper.parent.parent / 'Cargo.toml').read_text())['package']['name'] == 'applecider'
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            sdk = root / 'sdk'
            sdk.mkdir()
            (sdk / 'src').mkdir()
            (sdk / 'Cargo.toml').write_text('[package]\nname="applecider"\nversion="0.1.0"\nedition="2024"\nlicense="MIT"\ndescription="Release test fixture"\n')
            (sdk / 'src/lib.rs').write_text('#[derive(Default)] pub struct Store;\npub mod store { pub type EventStore = super::Store; }\npub mod sdk { pub struct WebSocketClient; }\n#[test] fn fixture() { assert_eq!(2 + 2, 4); }\n')
            (sdk / '.gitignore').write_text('/target\n')
            (sdk / 'CHANGELOG.md').write_text('## [0.1.0]\nLocal fixture.\n')
            env = dict(os.environ, RUSTUP_TOOLCHAIN='1.100.1', CARGO_HOME=str(root / 'cargo-cache'))
            def run(*args, cwd=sdk):
                result = subprocess.run(args, cwd=cwd, env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
                self.assertEqual(result.returncode, 0, result.stdout)
                return result.stdout.strip()
            def commit(path):
                run('git', 'init', '--initial-branch=master', cwd=path)
                run('git', 'add', '.', cwd=path)
                run('git', '-c', 'user.name=Release test', '-c', 'user.email=release-test@example.invalid', '-c', 'commit.gpgsign=false', 'commit', '-m', 'fixture', cwd=path)
                return run('git', 'rev-parse', 'HEAD', cwd=path)
            run('cargo', 'generate-lockfile', '--offline')
            sha = commit(sdk)
            project = sdk
            if not library:
                project = root / 'client'
                (project / 'src').mkdir(parents=True)
                (project / 'Cargo.toml').write_text('[package]\nname="release-fixture"\nversion="0.1.0"\nedition="2024"\n[dependencies]\napplecider={git=' + json.dumps(sdk.as_uri()) + ',rev=' + json.dumps(sha) + '}\n')
                (project / 'src/main.rs').write_text('fn main() { let _ = applecider::store::EventStore::default(); println!("fixture ok"); }\n')
                (project / '.gitignore').write_text('/target\n')
                (project / 'CHANGELOG.md').write_text('## [0.1.0]\nLocal fixture.\n')
                run('cargo', 'generate-lockfile', cwd=project)
                commit(project)
            env['CARGO_NET_OFFLINE'] = 'true'
            run(sys.executable, '-B', str(helper), '0.1.0', '--check', cwd=project)
            output = root / 'artifacts'
            run(sys.executable, '-B', str(helper), '0.1.0', str(output), cwd=project)
            identity = json.loads((output / 'release.json').read_text())
            self.assertEqual(identity['sdk_commit'], sha)
            for line in (output / 'SHA256SUMS').read_text().splitlines():
                digest, name = line.split('  ', 1)
                self.assertEqual(hashlib.sha256((output / name).read_bytes()).hexdigest(), digest)
            if library:
                self.assertTrue((output / 'applecider-0.1.0.crate').is_file())
            else:
                with tarfile.open(output / 'release-fixture-0.1.0-x86_64-unknown-linux-gnu.tar.gz') as stream:
                    stream.extractall(root / 'installed', filter='data')
                self.assertEqual(run(str(root / 'installed/release-fixture')), 'fixture ok')
            self.assertEqual(run('git', 'tag', '--list', cwd=project), '')
            self.assertEqual(run('git', 'status', '--porcelain', cwd=project), '')


if __name__ == '__main__':
    unittest.main()
