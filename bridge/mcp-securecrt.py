# $language = "Python3"
# $interface = "1.0"

"""SecureCRT native adapter. Run through Script > Run, not external Python.

All crt calls remain on the SecureCRT script thread. Rust owns command parsing,
policy, lifecycle, output storage and audit. Native waits are at most one second.
"""
import errno
import hashlib
import hmac
import json
import platform
import select
import socket
import sys
import time
import uuid
from pathlib import Path

BRIDGE_VERSION = "0.7.0"
SCRIPT_SHA256 = None
PROTOCOL_VERSION = 2
MAX_FRAME = 262144
MAX_CHUNK = 65536
LEASE_MS = 120000
SCREEN_MS = 30000
WATCHDOG_MS = 10000
PROMPT_READINESS_MS = 500
PROMPT_READINESS_MAX_MS = 1500
PROMPT_SAMPLE_MS = 10


def fail(message):
    raise ValueError(message)


def notify(app, message, title):
    """A missing active tab must not prevent the listener from starting."""
    try:
        app.Dialog.MessageBox(message, title)
    except Exception:
        # SecureCRT can expose a reduced UI object before the first tab exists.
        pass


def sleep(app, milliseconds):
    try:
        if int(app.GetTabCount()) == 0:
            time.sleep(milliseconds / 1000.0)
            return
    except Exception:
        # A reduced app object may not expose tab enumeration before the first tab.
        time.sleep(milliseconds / 1000.0)
        return
    # Preserve SecureCRT cancellation errors when a real tab is present.
    app.Sleep(milliseconds)


def integer(value, name, low, high):
    if type(value) is not int or not low <= value <= high:
        fail("invalid {0}: expected integer in [{1}, {2}]".format(name, low, high))
    return value


def string(value, name, maximum=65536):
    if not isinstance(value, str) or not value or len(value.encode('utf-8')) > maximum:
        fail("invalid " + name)
    return value


def metadata(tab):
    result = {}
    for key, name in (("Hostname", "configured_host"), ("Username", "configured_user"),
                      ("Protocol Name", "protocol"), ("Port", "port")):
        try:
            result[name] = tab.Session.Config.GetOption(key)
        except Exception:
            result[name] = None
    return result


def probe_capabilities(app):
    """Read API availability without sending input or consuming terminal data."""
    def available(root, path):
        if root is None:
            return None
        try:
            for part in path.split('.'):
                root = getattr(root, part)
            methods = ('GetTabCount', 'GetTab', 'Sleep', 'MessageBox', 'Activate',
                       'GetOption', 'Get2', 'ReadString', 'Send')
            return callable(root) if path.split('.')[-1] in methods else root is not None
        except Exception:
            return False
    result = {'crt.' + name: available(app, name) for name in
              ('GetTabCount', 'GetTab', 'Sleep', 'Dialog.MessageBox', 'ScriptFullName', 'Version')}
    tab = None
    try:
        count = int(app.GetTabCount())
        if count:
            tab = app.GetTab(1)
    except Exception:
        result['crt.GetTabCount'] = False
    for name in ('Caption', 'Index', 'Activate', 'Session.Connected', 'Session.Config.GetOption',
                 'Screen.Get2', 'Screen.CurrentRow', 'Screen.CurrentColumn', 'Screen.Rows',
                 'Screen.Columns', 'Screen.ReadString', 'Screen.MatchIndex',
                 'Screen.Synchronous', 'Screen.IgnoreEscape', 'Screen.Send'):
        result['tab.' + name] = available(tab, name)
    return result


class NativeAdapter:
    def __init__(self, app, now=None):
        self.app = app
        self.now = now or (lambda: int(time.time() * 1000))
        self.instance = str(uuid.uuid4())
        self.last_clock = self.now()
        self.sessions, self.tokens, self.captures, self.unresolved_sessions, self.attachments = {}, {}, {}, {}, {}
        self.request_deadline = None
        self.send_attempted = False
        self.owner = 'legacy'
        self.metrics = dict(requests=0, native_reads=0, native_read_ms=0, chunks=0, bytes=0,
                            drain_budget_extensions=0, lease_renewals=0, context_rejections=0,
                            connections=0, prompt_readiness_extensions=0)

    @property
    def capture(self):
        return next(iter(self.captures.values()), None)

    @property
    def unresolved(self):
        return next(iter(self.unresolved_sessions.values()), None)

    def _alive(self, entry):
        try:
            return (not entry['revoked'] and entry['tab'].Session.Connected
                    and 1 <= entry['tab'].Index <= self.app.GetTabCount()
                    and entry['tab'].Caption == entry['caption']
                    and metadata(entry['tab']) == entry['metadata'])
        except Exception:
            return False

    def maintain(self):
        now = self.now()
        if now < self.last_clock:
            # Never extend the life of proof material by moving the clock back.
            self.tokens.clear()
            self.attachments.clear()
            for entry in self.sessions.values():
                entry.pop('proof', None)
                entry['expires'] = now - 1
            for capture in self.captures.values():
                capture['until'] = now
        self.last_clock = now
        for entry in self.sessions.values():
            if not self._alive(entry): entry['revoked'] = True
        self.tokens = {k: v for k, v in self.tokens.items() if self.now() <= v['expires']}
        for c in list(self.captures.values()):
            if (self.now() >= c['until'] or self.now() - c['heartbeat'] > WATCHDOG_MS
                    or not self._alive(c['entry'])):
                expired = self.now() >= c['until']
                self.end(c['id'], False)
                self.unresolved_sessions[c['session']]['deadline_expired'] = expired
        self.attachments = {k: a for k, a in self.attachments.items()
                            if self.now() <= a['expires'] and self._alive(a['entry'])}
        protected = {c['session'] for c in self.captures.values()} | set(self.unresolved_sessions)
        protected |= {a['session'] for a in self.attachments.values()}
        self.sessions = {k: v for k, v in self.sessions.items()
                         if k in protected or (not v['revoked'] and self.now() <= v['expires'])}

    def _session(self, sid):
        e = self.sessions.get(sid)
        protected = (any(c['session'] == sid for c in self.captures.values())
                     or sid in self.unresolved_sessions
                     or any(a['session'] == sid and self.now() <= a['expires'] for a in self.attachments.values()))
        if not e or not self._alive(e) or (self.now() > e['expires'] and not protected):
            fail('stale_session: list sessions again; never substitute a tab index')
        e['expires'] = self.now() + LEASE_MS
        self.metrics['lease_renewals'] += 1
        return e

    def list_sessions(self):
        self.maintain()
        result, live = [], {}
        # Correlate the retained native objects once per discovery. The index is
        # temporary and must never become the identity of a new attachment.
        for sid, entry in self.sessions.items():
            if self._alive(entry):
                position = entry['tab'].Index
                if position in live:
                    fail('unstable_screen: tab identities changed during discovery')
                live[position] = (sid, entry)
        for index in range(1, self.app.GetTabCount() + 1):
            tab = self.app.GetTab(index)
            if not tab.Session.Connected:
                result.append(dict(id=None, index=index, caption=tab.Caption, connected=False))
                continue
            found = live.get(index)
            if found:
                sid, e = found
                if not self._alive(e) or e['tab'].Index != index or metadata(tab) != e['metadata']:
                    fail('unstable_screen: tab changed during discovery')
                e['expires'] = self.now() + LEASE_MS
            else:
                if len(self.sessions) >= 128: fail('session_limit')
                sid = self.instance + '/' + str(uuid.uuid4())
                e = dict(tab=tab, caption=tab.Caption, metadata=metadata(tab), revoked=False, expires=self.now() + LEASE_MS)
                self.sessions[sid] = e
            result.append(dict(id=sid, index=index, caption=tab.Caption, connected=True,
                               lease_expires_ms=e['expires'], unresolved=self.unresolved_sessions.get(sid), **e['metadata']))
        return dict(bridge_instance=self.instance, sessions=result,
                    unresolved=self.unresolved, unresolved_sessions=list(self.unresolved_sessions.values()),
                    max_active_captures=16)

    def _input(self, entry):
        s = entry['tab'].Screen
        # Get2 can pump native rendering on macOS. Never combine the pre-read
        # cursor with the post-read line (a prompt's trailing space can arrive
        # during Get2 and otherwise look like operator input on the next call).
        for _ in range(4):
            row, columns = int(s.CurrentRow), int(s.Columns)
            line = s.Get2(row, 1, row, columns).rstrip()
            column = int(s.CurrentColumn)
            if row == int(s.CurrentRow) and columns == int(s.Columns):
                # Get2 appends a row newline on macOS even for a partial row;
                # the remote prompt has no such newline. Keep its spaces only.
                prefix = s.Get2(row, 1, row, column - 1).rstrip('\r\n') if column > 1 else ''
                if column != int(s.CurrentColumn) or row != int(s.CurrentRow):
                    continue
                return dict(current_line=line, cursor_row=row,
                            cursor_column=column, columns=columns, input_prefix=prefix)
        fail('unstable_screen: native rendering changed during input snapshot; nothing sent')

    def _screen(self, entry):
        s = entry['tab'].Screen
        rows, columns = int(s.Rows), int(s.Columns)
        previous = None
        for _ in range(6):
            text = s.Get2(1, 1, rows, columns)
            if len(text.encode('utf-8')) > MAX_CHUNK: fail('screen_too_large: resize the terminal')
            result = self._input(entry)
            frame = (text, result)
            if frame == previous:
                break
            if previous is not None:
                sleep(self.app, PROMPT_SAMPLE_MS)
            previous = frame
        else:
            fail('unstable_screen: wait for a stable native frame before requesting a token')
        if rows != int(s.Rows) or columns != int(s.Columns) or not self._alive(entry):
            fail('unstable_screen: identity or dimensions changed')
        digest = hashlib.sha256(json.dumps([text, rows, result], sort_keys=True).encode('utf-8')).hexdigest()
        result.update(text=text, rows=rows, digest=digest)
        return result

    def read_screen(self, session):
        e = self._session(session)
        result = self._screen(e)
        proof = e.get('proof')
        if proof and (proof['expires'] <= self.now() or proof['digest'] != result['digest']):
            e.pop('proof', None)
        result['probe_frame_unchanged'] = bool(e.get('proof')) and e['proof']['owner'] == self.owner
        token = str(uuid.uuid4())
        self.tokens = {k: v for k, v in self.tokens.items()
                       if v['session'] != session and v['expires'] >= self.now()}
        self.tokens[token] = dict(session=session, owner=self.owner, digest=result.pop('digest'), expires=self.now() + SCREEN_MS)
        result.update(session=session, screen_token=token, token_expires_ms=self.now() + SCREEN_MS,
                      configured_endpoint=e['metadata'], session_lease_expires_ms=e['expires'],
                      active_capture=next((dict(capture_id=c['id']) for c in self.captures.values() if c['session'] == session), None),
                      unresolved=self.unresolved_sessions.get(session),
                      context_warning='Configured endpoint is not proof of the current nested SSH target.')
        return result

    def _guard(self, session, screen_token, expected_prompt, return_context=False):
        if isinstance(screen_token, str) and screen_token.startswith('attachment:'):
            a = self._attachment(screen_token[len('attachment:'):], write=True)
            if a['session'] != session: fail('attachment_mismatch')
            self._attachment_context(a)
            return (a['entry'], dict(a['context'])) if return_context else a['entry']
        e = self._session(session)
        prompt = string(expected_prompt, 'expected_prompt', 512).rstrip()
        if not prompt or any(ord(c) < 32 for c in prompt): fail('invalid expected_prompt')
        token = self.tokens.pop(screen_token, None)
        current = self._screen(e)
        if (not token or token['owner'] != self.owner or token['session'] != session or self.now() > token['expires']
                or token['digest'] != current['digest']):
            self.metrics['context_rejections'] += 1
            fail('stale_screen: read the terminal again before sending')
        if current['current_line'] != prompt:
            self.metrics['context_rejections'] += 1
            fail('prompt_mismatch: target is not at the expected input context')
        return (e, dict(current)) if return_context else e

    def _before_send(self):
        if self.request_deadline is not None and self.now() >= self.request_deadline:
            fail('expired request immediately before native send; nothing sent')

    def _ownership(self, session):
        for a in self.attachments.values():
            if (a['session'] == session and a['mode'] == 'exclusive' and a['owner'] != self.owner
                    and self.now() <= a['expires']):
                fail('ownership_conflict: another connector owns this session; no input sent')

    def checked_begin(self, session, attachment_id, text, capture_id, runtime_ms, guard,
                      expected_prompt=None, completion_marker=None):
        self.maintain()
        a = self._attachment(attachment_id, write=True)
        if session != a['session'] or not completion_marker or not isinstance(guard, dict):
            fail('target_changed: invalid checked attachment')
        if expected_prompt is not None and expected_prompt.rstrip() != a['context']['current_line']:
            fail('prompt_mismatch')
        if 'screen_token' in guard:
            frame = self.tokens.pop(guard['screen_token'], None)
            if not frame or frame['session'] != session or frame['owner'] != self.owner:
                fail('stale_screen: inspect the bound screen')
            frame['probe'] = True
        else:
            frame = a['entry'].get('proof')
            if (not frame or frame['id'] != guard.get('verification_id') or
                    frame['owner'] != self.owner or frame['aid'] != attachment_id):
                fail('target_unverified: recheck the original attachment')
            a['entry'].pop('proof')
        return self._begin(session, 'attachment:' + attachment_id, a['context']['current_line'],
                           text, capture_id, runtime_ms, completion_marker, frame)

    def begin(self, session, screen_token, expected_prompt, text, capture_id, runtime_ms,
              completion_marker=None):
        return self._begin(session, screen_token, expected_prompt, text, capture_id,
                           runtime_ms, completion_marker, None)

    def _begin(self, session, screen_token, expected_prompt, text, capture_id, runtime_ms,
               completion_marker, check):
        self.maintain()
        self._ownership(session)
        if any(c['session'] == session for c in self.captures.values()): fail('busy: this session has an active capture')
        if session in self.unresolved_sessions: fail('unresolved: inspect the previous command and acknowledge idle first')
        if len(self.captures) >= 16: fail('capture_limit')
        text = string(text, 'text')
        string(capture_id, 'capture_id', 128)
        if capture_id in self.captures: fail('capture_id conflict')
        integer(runtime_ms, 'runtime_ms', 1000, 3600000)
        if completion_marker is not None: string(completion_marker, 'completion_marker', 128)
        if any(ord(c) < 32 or ord(c) == 127 for c in text): fail('control characters are not accepted in commands')
        e, guarded = self._guard(session, screen_token, expected_prompt, True)
        # Another verified Tab can have been selected after this attachment was
        # created. Select the retained target again for this actual dispatch;
        # macOS native Send can otherwise leave the inactive input lane queued.
        e['tab'].Activate()
        # Activate queues native focus/input changes on macOS. Yield before
        # validating again and sending, as attach does for its first binding.
        sleep(self.app, PROMPT_SAMPLE_MS)
        if not self._alive(e):
            fail('stale_session: retained target changed during native selection; nothing sent')
        if 'digest' in guarded:
            if self._screen(e)['digest'] != guarded['digest']:
                fail('stale_screen: verified frame changed during native selection; nothing sent')
        elif self._input(e) != guarded:
            fail('context_changed: verified input changed during native selection; nothing sent')
        if check:
            line = guarded['current_line']
            if not line.endswith(('$', '#', '%')) or any(
                    x in line.lower() for x in ('password', 'passphrase', '--more--', '密码', 'otp:', 'verification code')):
                fail('input_context_required')
            if self.now() >= check['expires'] or self._screen(e)['digest'] != check['digest']:
                fail('stale_screen: checked frame changed or expired')
        s = e['tab'].Screen
        self._before_send()
        self.captures[capture_id] = dict(id=capture_id, session=session, entry=e, owner=self.owner,
            until=self.now() + runtime_ms, heartbeat=self.now(), old_sync=s.Synchronous,
            old_ignore=s.IgnoreEscape, completion_marker=completion_marker, pending=b'',
            probe=bool(check and check.get('probe')),
            attachment_id=screen_token[len('attachment:'):] if screen_token.startswith('attachment:') else None)
        try:
            s.Synchronous = True
            s.IgnoreEscape = True
            if check and (self._screen(e)['digest'] != check['digest'] or self.now() >= check['expires']):
                fail('stale_screen: checked frame changed or expired')
            if not self._alive(e):
                fail('stale_session: native target changed before send')
            self._before_send()
            e.pop('proof', None)
            self.tokens = {k: v for k, v in self.tokens.items() if v['session'] != session}
        except Exception:
            old = self.captures.pop(capture_id)
            try:
                s.Synchronous, s.IgnoreEscape = old['old_sync'], old['old_ignore']
            except Exception:
                self.unresolved_sessions[session] = dict(session=session, capture_id=capture_id, owner=self.owner)
            raise
        try:
            self.send_attempted = True
            s.Send(text + '\r')
        except Exception:
            self.end(capture_id, False)
            fail('send_unknown: native send failed; command may already have been delivered')
        return dict(capture_id=capture_id, sent=True, checked=bool(check))

    def poll(self, capture_id, wait_for=None):
        return self.poll_bulk(capture_id, wait_for=wait_for, max_reads=1)

    def poll_bulk(self, capture_id, wait_for=None, max_reads=128):
        integer(max_reads, 'max_reads', 1, 256)
        self.maintain()
        c = self.captures.get(capture_id)
        if not c:
            old = next((u for u in self.unresolved_sessions.values() if u['capture_id'] == capture_id), None)
            if old and old.get('deadline_expired'):
                return dict(text='', overflow=False, expired=True, capture_may_be_incomplete=True)
            fail('capture_mismatch: capture expired, disconnected or ended; outcome unknown')
        if c['owner'] != self.owner: fail('ownership_conflict')
        c['heartbeat'] = self.now()
        attachment = self.attachments.get(c.get('attachment_id'))
        if attachment: attachment['expires'] = self.now() + 600000
        s = c['entry']['tab'].Screen
        patterns = ['\n']
        if wait_for is not None:
            string(wait_for, 'wait_for', 512)
            if any(ord(ch) < 32 for ch in wait_for): fail('invalid wait_for')
            patterns.insert(0, wait_for)
        started = time.monotonic()
        # SecureCRT exposes a synchronous ReadString API rather than a readable
        # byte stream. Keep the first read short for fair scheduling, then give a
        # continuously producing command a larger drain window so large output
        # does not devolve into one native call per line.
        drain_budget_ms = 12
        count, uncertain, overflow = 0, False, False
        pending = c['pending']
        # Local batching removes one socket round-trip + Rust sleep per output line.
        # Never pass a fractional/zero timeout: supported native API uses seconds.
        draining_pending = bool(pending)
        while not draining_pending and len(pending) < MAX_CHUNK and count < max_reads:
            read_started = time.monotonic()
            text = s.ReadString(patterns, 1)
            elapsed = (time.monotonic() - read_started) * 1000
            self.metrics['native_reads'] += 1
            self.metrics['native_read_ms'] += elapsed
            index = int(s.MatchIndex)
            matched = 1 <= index <= len(patterns)
            if matched: text += patterns[index - 1]
            uncertain |= not matched
            data = text.encode('utf-8')
            # The native API itself allocates its string before Python can bound it.
            # Bound retained native overflow; disclose actual loss, never silently hide it.
            if len(data) > 16 * 1024 * 1024:
                data = data[:16 * 1024 * 1024].decode('utf-8', errors='ignore').encode('utf-8')
                overflow = True
            pending += data
            count += 1
            if data and count >= 2 and drain_budget_ms < 75:
                drain_budget_ms = 75
                self.metrics['drain_budget_extensions'] += 1
            marker = c.get('completion_marker')
            boundary = marker and any(line.rstrip('\r').startswith(marker + ' ') for line in text.split('\n'))
            if (boundary or not matched or (wait_for and index == 1) or overflow
                    or elapsed > 2 or time.monotonic() - started >= drain_budget_ms / 1000): break
        end = min(len(pending), MAX_CHUNK)
        while end and end < len(pending) and (pending[end] & 0xC0) == 0x80: end -= 1
        # Use a view while draining an already-read long line. Copy only the
        # response chunk, never the entire remaining native buffer per poll.
        data = bytes(pending[:end])
        c['pending'] = memoryview(pending)[end:] if end < len(pending) else b''
        self.metrics['chunks'] += 1
        self.metrics['bytes'] += len(data)
        return dict(text=data.decode('utf-8'), overflow=overflow,
                    pending_bytes=len(c['pending']), native_reads=count,
                    native_read_ms=(time.monotonic()-started)*1000,
                    expired=self.now() >= c['until'], capture_may_be_incomplete=uncertain)

    def end(self, capture_id, confirmed_complete=False):
        if type(confirmed_complete) is not bool: fail('invalid confirmed_complete')
        c = self.captures.get(capture_id)
        if not c:
            if any(u['capture_id'] == capture_id for u in self.unresolved_sessions.values()):
                return dict(released=True, unresolved=True)
            fail('capture_mismatch')
        # maintain() also ends expired captures independent of the request owner.
        self.captures.pop(capture_id)
        sid = c['session']
        c['entry']['expires'] = self.now() + LEASE_MS
        if not confirmed_complete: self.unresolved_sessions[sid] = dict(session=sid, capture_id=c['id'], owner=c['owner'])
        errors = []
        attachment = self.attachments.get(c.get('attachment_id'))
        if confirmed_complete and c.get('completion_marker') and attachment:
            # ReadString leaves the following prompt in SecureCRT's pre-display
            # buffer. Synchronous=False does not reliably drain that buffer on
            # macOS. Consume only the original prompt, without sending input;
            # the next request still validates the exact line/cursor boundary.
            try:
                expected = attachment['context']['current_line']
                current, context = self._input(c['entry']), attachment['context']
                if any(current[key] != context[key] for key in
                       ('current_line', 'cursor_column', 'columns', 'input_prefix')):
                    # Match the full native prefix, including prompt whitespace.
                    # Matching only rstrip() text leaves the final space queued
                    # and the cursor permanently short of its original boundary.
                    c['entry']['tab'].Screen.ReadString([context['input_prefix'] or expected], 1)
            except Exception as exc:
                errors.append(type(exc).__name__)
        for prop, value in (('Synchronous', c['old_sync']), ('IgnoreEscape', c['old_ignore'])):
            try: setattr(c['entry']['tab'].Screen, prop, value)
            except Exception as exc: errors.append(type(exc).__name__)
        if errors: self.unresolved_sessions[sid] = dict(session=sid, capture_id=c['id'], owner=c['owner'])
        if attachment:
            # The owner confirms completion only after Rust parsed this capture's POSIX
            # marker. A prompt/snapshot/unknown result grants NO redraw/rebase credit.
            owned_complete = bool(confirmed_complete and not errors and c.get('completion_marker'))
            attachment['awaiting_prompt'] = owned_complete
            attachment['completion_marker'] = c.get('completion_marker') if owned_complete else None
            attachment['expires'] = self.now() + 600000
        ready = False
        if attachment and c.get('probe') and owned_complete and self.owner == c['owner']:
            try:
                self._attachment_context(attachment)
                frame = self._screen(c['entry'])
                if all(frame[k] == v for k, v in attachment['context'].items()):
                    c['entry']['proof'] = dict(id=capture_id, owner=c['owner'], aid=c['attachment_id'],
                                               digest=frame['digest'], expires=self.now() + SCREEN_MS)
                    ready = True
            except Exception:
                c['entry'].pop('proof', None)
        return dict(released=True, verification_ready=ready, unresolved=sid in self.unresolved_sessions, restore_errors=errors)

    def interrupt(self, session, capture_id):
        c = self.captures.get(capture_id) or self.unresolved_sessions.get(session)
        if not c or c.get('id', c.get('capture_id')) != capture_id or c['session'] != session:
            fail('capture_mismatch: refusing to interrupt an unrelated foreground program')
        if 'owner' in c and c['owner'] != self.owner: fail('ownership_conflict')
        self._ownership(session)
        e = self._session(session)
        self._before_send()
        try:
            self.send_attempted = True
            e['tab'].Screen.Send('\x03')
        finally:
            if capture_id in self.captures: self.end(capture_id, False)
        return dict(interrupt_sent=True, remote_termination_confirmed=False)

    def acknowledge_idle(self, session, screen_token, expected_prompt):
        if any(c['session'] == session for c in self.captures.values()): fail('busy: cannot acknowledge idle during capture')
        if not isinstance(screen_token, str) or screen_token.startswith('attachment:'):
            fail('stale_screen: acknowledgement requires a fresh full screen token')
        self._ownership(session)
        self._guard(session, screen_token, expected_prompt)
        self.unresolved_sessions.pop(session, None)
        self.sessions[session].pop('proof', None)
        result = dict(idle_acknowledged=True, remote_termination_confirmed=False)
        try: result['screen'] = self.read_screen(session)
        except Exception as exc: result.update(screen_error=str(exc), action='read_screen before the next operation')
        # An explicit recovery changes context; old attachments must be re-established.
        self.attachments = {k: a for k, a in self.attachments.items() if a['session'] != session}
        return result

    def send_text(self, session, screen_token, expected_prompt, text, append_enter=False):
        if any(c['session'] == session for c in self.captures.values()) or session in self.unresolved_sessions:
            fail('busy: raw input requires an idle session')
        self._ownership(session)
        if type(append_enter) is not bool: fail('invalid append_enter')
        string(text, 'text', 8192)
        e = self._guard(session, screen_token, expected_prompt)
        self._before_send()
        e.pop('proof', None)
        self.unresolved_sessions[session] = dict(session=session, capture_id='raw-' + str(uuid.uuid4()), owner=self.owner)
        self.send_attempted = True
        e['tab'].Screen.Send(text + ('\r' if append_enter else ''))
        return dict(sent=True, unresolved=self.unresolved_sessions[session])

    def focus_session(self, session):
        self._session(session)['tab'].Activate()
        return dict(focused=True)

    def attach(self, session, mode='shared', expected_prompt=None):
        if mode not in ('shared', 'exclusive', 'observe'): fail('invalid ownership mode')
        self.maintain()
        e = self._session(session)
        if len(self.attachments) >= 128: fail('attachment_limit')
        self._ownership(session)
        if mode == 'exclusive' and any(a['session'] == session and a['owner'] != self.owner for a in self.attachments.values()):
            fail('ownership_conflict')
        if mode != 'observe':
            if any(c['session'] == session for c in self.captures.values()):
                fail('busy: bind an execution attachment only after the current capture ends')
            # macOS may leave an inactive Tab's native input/capture lane lazy
            # after a script restart. Select the retained, verified Tab before
            # sampling its execution context; never replace it by an index.
            e['tab'].Activate()
            sleep(self.app, PROMPT_SAMPLE_MS)
        context = self._screen(e)
        context = {key: context[key] for key in
                   ('current_line', 'cursor_row', 'cursor_column', 'columns', 'input_prefix')}
        if mode != 'observe':
            # Initial prompt rendering has no owned completion marker yet.
            # Bind only after its line/cursor boundary is quiet across native
            # event-loop yields, including a delayed trailing prompt space.
            stable = 0
            for _ in range(PROMPT_READINESS_MS // PROMPT_SAMPLE_MS):
                sleep(self.app, PROMPT_SAMPLE_MS)
                current = self._input(e)
                stable = stable + 1 if current == context else 0
                context = current
                if stable >= 2:
                    break
            else:
                fail('unstable_screen: initial input boundary did not settle; nothing sent')
        if expected_prompt is not None and context['current_line'] != expected_prompt.rstrip(): fail('prompt_mismatch')
        if expected_prompt is None and mode != 'observe':
            line = context['current_line']
            if (not line.endswith(('$', '#', '%'))
                    or any(x in line.lower() for x in ('password', 'passphrase', '--more--', '密码'))):
                fail('input_context_required: inspect terminal and provide an explicit expected_prompt')
        aid = self.instance + '/attachment/' + str(uuid.uuid4())
        self.attachments[aid] = dict(session=session, entry=e, mode=mode, context=context,
                                    owner=self.owner, expires=self.now()+600000)
        return dict(attachment_id=aid, session=session, mode=mode, current_line=context['current_line'],
                    lease_expires_ms=self.now()+600000, attachment_expires_ms=self.attachments[aid]['expires'],
                    session_lease_expires_ms=e['expires'], configured_endpoint=e['metadata'],
                    configured_endpoint_fingerprint=hashlib.sha256(json.dumps(e['metadata'],sort_keys=True).encode()).hexdigest(),
                    authenticated_host_fingerprint=None, native_keyboard_lock=False,
                    input_detection='sampled-context-only', unresolved=self.unresolved_sessions.get(session))

    def _attachment(self, attachment_id, write=False):
        a = self.attachments.get(attachment_id)
        if not a or self.now() > a['expires'] or not self._alive(a['entry']): fail('stale_attachment: attach again after inspecting the target')
        if a['owner'] != self.owner: fail('ownership_conflict')
        if write and a['mode'] == 'observe': fail('observe attachment does not permit writes')
        a['expires'] = self.now() + 600000
        a['entry']['expires'] = self.now() + LEASE_MS
        return a

    def _attachment_context(self, a):
        if a.get('awaiting_prompt') and a.get('completion_marker'):
            # A completion marker is NOT terminal input readiness. SecureCRT can render
            # the line, cursor and scroll position separately. Rebase only after TWO
            # samples of the original prompt/input boundary; never use a whole-screen
            # digest or accept a new prompt. The row may change due to owned output.
            expected = a['context']
            started = time.monotonic()
            request_until = None
            if self.request_deadline is not None:
                request_until = started + max(0, self.request_deadline - self.now()) / 1000
            overall_until = started + PROMPT_READINESS_MAX_MS / 1000
            if request_until is not None:
                overall_until = min(overall_until, request_until)
            until = min(started + PROMPT_READINESS_MS / 1000, overall_until)
            stable = 0
            saw_safe_transition = False
            extended = False
            # Iteration cap is additional protection even if a clock/Sleep misbehaves.
            for _ in range(PROMPT_READINESS_MAX_MS // PROMPT_SAMPLE_MS + 2):
                self._before_send()
                if time.monotonic() >= until:
                    if saw_safe_transition and not extended and until < overall_until:
                        extended = True
                        self.metrics['prompt_readiness_extensions'] += 1
                        until = overall_until
                        continue
                    break
                if self.now() > a['expires'] or not self._alive(a['entry']):
                    fail('stale_attachment: native session changed during prompt readiness; nothing sent')
                current = self._input(a['entry'])
                if current['columns'] != expected['columns']:
                    break  # Resize is not proof of a valid original input boundary.
                line, column = current['current_line'], current['cursor_column']
                if line == expected['current_line'] and column == expected['cursor_column']:
                    stable += 1
                    if stable == 2:
                        a['context'] = current
                        a['awaiting_prompt'] = False
                        return
                else:
                    stable = 0
                    marker = a['completion_marker']
                    suffix = line[len(marker) + 1:] if line.startswith(marker + ' ') else ''
                    owned_marker = (1 <= len(suffix) <= 3 and suffix.isascii()
                                    and suffix.isdigit() and int(suffix) <= 255)
                    # Wait through blank/owned-marker lines or a cursor still inside
                    # the original prompt. A cursor PAST its boundary may be typed
                    # whitespace hidden by rstrip(), so reject it like any half input.
                    pending_cursor = (line == expected['current_line']
                                      and 1 <= column < expected['cursor_column'])
                    if line and not owned_marker and not pending_cursor:
                        break  # Passwords, pagers, REPLs, changed prompts, typed input.
                    saw_safe_transition = True
                remaining_ms = int(round((until - time.monotonic()) * 1000))
                if remaining_ms <= 0:
                    break
                delay = min(PROMPT_SAMPLE_MS, remaining_ms)
                sleeper = getattr(self.app, 'Sleep', None)
                if callable(sleeper):
                    sleeper(delay)  # Yield to native rendering; NEVER send input here.
                else:
                    time.sleep(delay / 1000)
            # Keep the completion evidence on bounded refusal. A later EXPLICIT
            # intended request may revalidate the same attachment; we replay nothing.
        elif self._input(a['entry']) == a['context']:
            return
        self.metrics['context_rejections'] += 1
        fail('context_changed: original prompt/input boundary not stable within readiness budget '
             'or unexpected input detected; inspect the same terminal; nothing sent')

    def heartbeat(self, attachment_id):
        a = self._attachment(attachment_id)
        unchanged = self._input(a['entry']) == a['context']
        if not unchanged and a['entry'].get('proof', {}).get('aid') == attachment_id:
            a['entry'].pop('proof', None)
        return dict(attachment_id=attachment_id, session=a['session'], lease_expires_ms=a['expires'],
                    attachment_expires_ms=a['expires'], session_lease_expires_ms=a['entry']['expires'],
                    context_unchanged=unchanged,
                    unresolved=self.unresolved_sessions.get(a['session']))

    def detach(self, attachment_id):
        a = self._attachment(attachment_id)
        self.attachments.pop(attachment_id)
        return dict(detached=True, session=a['session'], sent=False, remote_termination_confirmed=False)

    def prepare_and_begin(self, text, capture_id, runtime_ms, session=None, attachment_id=None,
                          expected_prompt=None, completion_marker=None):
        if attachment_id:
            a = self._attachment(attachment_id, write=True)
            if session is not None and session != a['session']: fail('attachment_mismatch')
            session = a['session']
            token = 'attachment:' + attachment_id
            prompt = a['context']['current_line']
            if expected_prompt is not None:
                expected = string(expected_prompt, 'expected_prompt', 512).rstrip()
                current = self._input(a['entry'])['current_line']
                if current != expected:
                    fail('prompt_mismatch')
        else:
            view = self.read_screen(session)
            prompt, token = view['current_line'], view['screen_token']
            if expected_prompt is not None and prompt != expected_prompt.rstrip(): fail('prompt_mismatch')
            if expected_prompt is None and (not prompt.endswith(('$','#','%')) or any(x in prompt.lower() for x in ('password','passphrase','--more--','密码'))):
                fail('input_context_required: inspect terminal and provide expected_prompt')
        return self.begin(session, token, prompt, text, capture_id, runtime_ms, completion_marker)

    def stream_write(self, capture_id, text, append_enter=True):
        c = self.captures.get(capture_id)
        if not c: fail('capture_mismatch')
        if c['owner'] != self.owner: fail('ownership_conflict')
        string(text, 'text', 8192)
        if type(append_enter) is not bool: fail('invalid append_enter')
        self._before_send()
        self.send_attempted = True
        c['entry']['tab'].Screen.Send(text + ('\r' if append_enter else ''))
        return dict(sent=True, capture_id=capture_id)

    def ping(self):
        self.maintain()
        return dict(bridge_version=BRIDGE_VERSION, protocol_version=PROTOCOL_VERSION,
                    bridge_instance=self.instance, python=sys.version.split()[0], platform=platform.system(),
                    architecture=platform.machine(), securecrt_version=str(getattr(self.app,'Version','unknown')),
                    os_version=platform.mac_ver()[0] if sys.platform == 'darwin' else platform.version(),
                    api_capabilities=probe_capabilities(self.app), api_probe='attribute_presence_only',
                    adapter_sha256=SCRIPT_SHA256,
                    securecrt_tabs=self.app.GetTabCount(), max_active_captures=16,
                    active_captures=len(self.captures),
                    capabilities=['session_leases','screen_tokens','bounded_poll','interrupt','delivery_evidence',
                                  'ack_fresh_view','persistent_ndjson','poll_bulk','attachments','prepare_and_begin','checked_begin','per_session_capture'],
                    unresolved=self.unresolved, unresolved_sessions=list(self.unresolved_sessions.values()),
                    metrics=self.metrics, native_quiet_wait_max_ms=1000, native_keyboard_lock=False)


METHODS = ('ping', 'list_sessions', 'read_screen', 'focus_session', 'begin', 'poll',
           'end', 'interrupt', 'acknowledge_idle', 'send_text', 'attach', 'heartbeat', 'detach', 'prepare_and_begin', 'checked_begin', 'poll_bulk', 'stream_write')


def handle_request(adapter, request, token):
    adapter.send_attempted = False
    response = dict(id='', protocol_version=PROTOCOL_VERSION,
                    bridge_instance=adapter.instance, ok=False, result=None, error=None)
    try:
        if not isinstance(request, dict):
            fail('invalid request')
        response['id'] = string(request.get('id'), 'id', 128)
        supplied = request.get('token')
        if not isinstance(supplied, str) or not hmac.compare_digest(supplied.encode(), token.encode()):
            fail('authentication failed')
        if type(request.get('protocol_version')) is not int or request['protocol_version'] != PROTOCOL_VERSION:
            fail('protocol_mismatch: upgrade and restart the SecureCRT adapter')
        deadline = integer(request.get('deadline_ms'), 'deadline_ms', 1, 2 ** 53)
        if deadline <= adapter.now() or deadline - adapter.now() > 60000:
            fail('expired or excessive request deadline; nothing was sent')
        method = request.get('method')
        if method not in METHODS:
            fail('unsupported method')
        params = request.get('params', {})
        if not isinstance(params, dict):
            fail('invalid params')
        adapter.owner = string(request.get('client_id', 'legacy'), 'client_id', 128)
        if method == 'end':
            capture = adapter.captures.get(params.get('capture_id'))
            if capture and capture['owner'] != adapter.owner:
                fail('ownership_conflict: cannot end another connector capture')
        adapter.metrics['requests'] += 1
        adapter.request_deadline = deadline
        try:
            result = getattr(adapter, method)(**params)
            response.update(ok=True, result=result)
        finally:
            adapter.request_deadline = None
    except Exception as exc:
        response['error'] = str(exc)[:1024]
        response['error_code'] = str(exc).split(':', 1)[0][:64]
    response['sent'] = (True if response['ok'] else None) if adapter.send_attempted else False
    return response


def serve(app, config, stop_event=None):
    if config.get('host') != '127.0.0.1': fail('bridge host must be 127.0.0.1')
    port=integer(config.get('port'),'port',1024,65535)
    token=string(config.get('token'),'token',256)
    if len(token)<32: fail('bridge token too short')
    adapter=NativeAdapter(app)
    listener=socket.socket(socket.AF_INET,socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE if sys.platform=='win32' else socket.SO_REUSEADDR,1)
    try:
        listener.bind(('127.0.0.1',port))
    except OSError as exc:
        listener.close()
        if exc.errno == errno.EADDRINUSE:
            notify(app,
                'SecureCRT MCP 已经在运行\n'
                '本地连接服务已启动，无需重复运行脚本。\n'
                '如需重启，请先关闭原脚本或重启 SecureCRT。',
                'SecureCRT MCP')
            return
        raise
    listener.listen(32); listener.setblocking(False)
    peers={}; next_maintenance=0
    def close(conn):
        peers.pop(conn,None)
        try: conn.close()
        except OSError: pass
    try:
        try:
            connected = sum(1 for index in range(1, app.GetTabCount() + 1)
                            if app.GetTab(index).Session.Connected)
        except Exception:
            connected = '待发现'
        notify(app,
            'SecureCRT MCP 已启动\n'
            '版本：' + BRIDGE_VERSION + '\n'
            '已连接 Tab：' + str(connected) + '\n'
            '本地连接服务已就绪；当前没有登录会话时，会话列表为空，登录后会自动发现。\n'
            '请点击“确定”继续。',
            'SecureCRT MCP 已就绪')
        while not (stop_event and stop_event.is_set()):
            now=time.monotonic()
            if now>=next_maintenance:
                adapter.maintain(); next_maintenance=now+0.1
            writers=[c for c,p in peers.items() if p['out']]
            readers=[listener]+[c for c,p in peers.items() if not p['out']]
            readable,writable,_=select.select(readers,writers,[],0.002 if adapter.captures else 0.02)
            for conn in readable:
                if conn is listener:
                    client,_=listener.accept(); client.setblocking(False)
                    client.setsockopt(socket.IPPROTO_TCP,socket.TCP_NODELAY,1)
                    if len(peers)>=32: client.close()
                    else:
                        peers[client]=dict(buffer=bytearray(),out=b'',deadline=now+5,keep=False)
                        adapter.metrics['connections']+=1
                    continue
                p=peers.get(conn)
                if not p: continue
                try:
                    chunk=conn.recv(min(65536,MAX_FRAME+1-len(p['buffer'])))
                    if not chunk: close(conn); continue
                    if not p['buffer']: p['deadline']=time.monotonic()+5
                    p['buffer'].extend(chunk)
                    if len(p['buffer'])>MAX_FRAME: raise ValueError('oversized request')
                    if b'\n' not in p['buffer']: continue
                    line,trailing=bytes(p['buffer']).split(b'\n',1)
                    # One in-flight exchange per lane. Pipelining is rejected, not ambiguously executed.
                    if trailing: raise ValueError('pipelined frames unsupported')
                    p['buffer'].clear()
                    request=json.loads(line.decode('utf-8'))
                    result=handle_request(adapter,request,token)
                    p['keep']=bool(isinstance(request,dict) and request.get('keep_alive') is True and result.get('ok'))
                    result['persistent']=p['keep']
                    p['out']=(json.dumps(result,ensure_ascii=False)+'\n').encode('utf-8')
                    if len(p['out'])>MAX_FRAME: raise ValueError('response too large')
                    p['deadline']=time.monotonic()+5
                except (BlockingIOError,InterruptedError): continue
                except Exception: close(conn)
            for conn in writable:
                p=peers.get(conn)
                if not p: continue
                try:
                    sent=conn.send(p['out']); p['out']=p['out'][sent:]
                    if not p['out']:
                        if not p['keep']: close(conn)
                        else: p['deadline']=time.monotonic()+60
                except (BlockingIOError,InterruptedError): pass
                except OSError: close(conn)
            for conn,p in list(peers.items()):
                if time.monotonic()>p['deadline']: close(conn)
            sleep(app, 1)
    finally:
        for cid in list(adapter.captures): adapter.end(cid,False)
        for conn in list(peers): close(conn)
        listener.close()


def main():
    global SCRIPT_SHA256
    if 'crt' not in globals():
        fail('Run this script inside SecureCRT via Script > Run, not external Python.')
    script = getattr(crt, 'ScriptFullName', globals().get('__file__'))
    if not script:
        fail('SecureCRT script path unavailable')
    SCRIPT_SHA256 = hashlib.sha256(Path(script).read_bytes()).hexdigest()
    config_path = Path(script).resolve().parent / 'bridge.json'
    with config_path.open('r', encoding='utf-8') as handle:
        config = json.load(handle)
    serve(crt, config)


if __name__ == '__main__' or 'crt' in globals():
    main()
