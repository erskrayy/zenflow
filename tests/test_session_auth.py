"""Session grants are tied to logind's session lifetime; no real authorization."""
from importlib.machinery import SourceFileLoader
from importlib.util import module_from_spec, spec_from_loader
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest import TestCase, mock
import subprocess
import contextlib
import io
import pwd
import os


class SessionAuthTests(TestCase):
    def setUp(self):
        loader = SourceFileLoader('session_auth', str(Path(__file__).parents[1] / 'packaging/zenflow-session'))
        spec = spec_from_loader(loader.name, loader)
        self.auth = module_from_spec(spec)
        loader.exec_module(self.auth)

    def test_grant_expires_when_session_identity_changes(self):
        with TemporaryDirectory() as directory:
            self.auth.GRANTS = Path(directory)
            with mock.patch.object(self.auth, 'session_identity', return_value='1000:42:9000'), mock.patch.object(self.auth, 'protected', return_value=True):
                self.auth.grant('1000', '3')
                self.assertTrue(self.auth.authorized('1000', '3'))
            with mock.patch.object(self.auth, 'session_identity', return_value='1000:43:10000'), mock.patch.object(self.auth, 'protected', return_value=True):
                self.assertFalse(self.auth.authorized('1000', '3'))

    def test_missing_grant_is_denied(self):
        with TemporaryDirectory() as directory:
            self.auth.GRANTS = Path(directory)
            self.assertFalse(self.auth.authorized('1000', '3'))

    def test_user_services_use_only_a_still_active_session_grant(self):
        uid = str(os.getuid())
        user = pwd.getpwuid(os.getuid()).pw_name
        with TemporaryDirectory() as directory:
            self.auth.GRANTS = Path(directory)
            (self.auth.GRANTS / (uid + '-9')).write_text('fixture')
            for valid, expected in [(True, 'yes'), (False, 'no')]:
                output = io.StringIO()
                with mock.patch.object(self.auth, 'authorized', return_value=valid), contextlib.redirect_stdout(output):
                    self.auth.main(['check-user', user])
                self.assertEqual(output.getvalue().strip(), expected)

    def test_only_active_local_session_owned_by_caller_can_unlock(self):
        healthy = 'User=1000\nRemote=no\nActive=yes\nType=wayland\nLeader=42\nTimestampMonotonic=9000\n'
        for response in [healthy.replace('User=1000', 'User=1001'), healthy.replace('Remote=no', 'Remote=yes'), healthy.replace('Active=yes', 'Active=no')]:
            with mock.patch.object(self.auth.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, response)):
                with self.assertRaises(ValueError):
                    self.auth.session_identity('1000', '3')
        with mock.patch.object(self.auth.subprocess, 'run', return_value=subprocess.CompletedProcess([], 0, healthy)):
            self.assertIn(':1000:42:9000', self.auth.session_identity('1000', '3'))

    def test_invalid_session_cannot_escape_grant_directory(self):
        for session in ['../x', '/tmp/x', '', '3;id']:
            with self.assertRaises(ValueError):
                self.auth.session_identity('1000', session)
