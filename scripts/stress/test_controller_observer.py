"""Observer SSH export diagnostics and two-layer transient tolerance (#1946)."""
import asyncio
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import AsyncMock, Mock, patch

from controller import (
    Controller,
    MAX_CONSECUTIVE_OBSERVER_FAILURES,
    OBSERVER_RETRY_BACKOFF_SECONDS,
    OBSERVER_STDERR_MAX_BYTES,
    bounded_stderr_tail,
)
from discovery import DiscoveryController
from plan import expand
from runtime import Gate, HOSTS, Journal

GIB, MIB = 1024**3, 1024**2
SUMMARY, _ = expand(
    json.loads(Path(__file__).with_name('x-series-plan.json').read_text())
)
STEPS = {s['id']: s for s in SUMMARY['degrade_steps']}
START = 1_000_000.0
QUORUM = {
    'quorumMode': 'explicit', 'quorumSize': 5, 'quorumThreshold': 4,
    'quorumByzantineTolerance': 1, 'quorumFaultTolerant': True,
    'quorumDegenerate': False, 'quorumAutoMembers': 0,
    'quorumGateIntersectionRefused': False,
}
REFERENCE = {
    'at': START, 'pid': 1, 'start': 'start-1', 'restarts': 0, 'binary': 'hash',
    'config': 'config-digest', 'node_key': 'peer-key-digest',
    'disk_free': 10 * GIB, 'disk_total': 20 * GIB, 'mem_available': GIB,
    'mem_total': 4 * GIB, 'swap': 0, 'rss': 350 * MIB,
}


def targets():
    return [{'role': role, 'rpc_url': f'https://node{i+1}.fresh.internal/rpc',
             'observer_ssh_target': f'botho@node{i+1}.fresh.internal'}
            for i, role in enumerate(HOSTS)]


def step_at(step, key):
    return START + STEPS[step][{'restore_at': 'restore'}.get(key, key) + '_offset']


class ObserverStderrBoundTests(unittest.TestCase):
    def test_oversized_ascii_stderr_is_bounded_to_512_bytes(self):
        raw = b'prefix-dropped:' + b'A' * 600 + b':tail-kept\r\n'
        tail = bounded_stderr_tail(raw)
        self.assertEqual(len(tail.encode('utf-8')), OBSERVER_STDERR_MAX_BYTES)
        self.assertTrue(tail.endswith(':tail-kept'))
        self.assertNotIn('prefix-dropped', tail)

    def test_oversized_multibyte_and_invalid_utf8_stay_within_512_utf8_bytes(self):
        for raw in (b'\xff' * 1000, ('é' * 400).encode('utf-8'), ('☃' * 300).encode('utf-8')):
            with self.subTest(first_byte=raw[0]):
                tail = bounded_stderr_tail(raw)
                encoded = tail.encode('utf-8')
                self.assertGreater(len(encoded), 0)
                self.assertLessEqual(len(encoded), OBSERVER_STDERR_MAX_BYTES)

    def test_control_characters_and_trailing_whitespace_are_sanitized(self):
        raw = b'ssh: \x00\x1b[31mkex_exchange_identification\x07\r\nConnection reset\tby peer' + b'\n' * 4000
        tail = bounded_stderr_tail(raw)
        self.assertIn('kex_exchange_identification', tail)
        self.assertTrue(tail.endswith('Connection reset by peer'))
        self.assertFalse(any(ord(ch) < 32 or 0x7f <= ord(ch) <= 0x9f for ch in tail))


class ControllerObserverToleranceTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.state = Path(self.tmp.name)
        self.now = START
        self.height = 100
        self._db_seq = 0
        self.c = self.make_controller()

    def make_controller(self, degrade=False):
        cls = DiscoveryController if degrade else Controller
        c = object.__new__(cls)
        c.state = self.state
        self._db_seq += 1
        db_name = f'journal-{self._db_seq}.sqlite'
        c.j = Journal(self.state / db_name, lambda: self.now)
        self.addCleanup(c.j.db.close)
        c.targets = {t['role']: dict(t) for t in targets()}
        c.config = {
            'run_id': 'q20261223-x2-obs',
            'node_sha256': 'hash',
            'observer_key': str(self.state / 'observer-key'),
            'known_hosts': str(self.state / 'known-hosts'),
            'infrastructure_end': START + 82 * 3600,
            'resource_baselines': {h: dict(REFERENCE) for h in HOSTS},
        }
        c.plan = {
            'network': 'botho-testnet', 'node_commit': 'commit',
            'genesis': f'{0:064x}', 'schema_version': 2 if degrade else 1,
            'seed': 7, 'phases': [],
            'faults': {'validator_degrade_phase': degrade},
        }
        c.degrade_steps = SUMMARY['degrade_steps'] if degrade else []
        c.events = []
        c.j.set('status', 'running')
        c.j.set('active_phase', 'sustained')
        c.j.set('setup_start', START - 8 * 3600)
        c.j.set('start', START)
        c.j.set('end', START + 72 * 3600)
        c.closed = False
        c.reconcile_wakeup = asyncio.Event()
        c.fresh = 0
        c.statuses = {}
        c.blocks = []
        c.wallets = []
        c.inventory = []
        c.spent = []
        c.inventory_initialized = False
        c.scan_lock = asyncio.Lock()
        c.admission_lock = asyncio.Lock()
        c.observer_retry_backoff = 0.0
        c.observer_sleep = AsyncMock()
        c.report = Mock()

        async def rpc(host, method, params=None, **_):
            if method == 'node_getStatus':
                base = {
                    'network': 'botho-testnet', 'gitCommit': 'commit',
                    'version': '0.6.0', 'synced': True,
                    'chainHeight': self.height, 'tipHash': f'{self.height:064x}',
                    'mintingActive': False, 'mempoolSize': 0,
                    'peerCount': 4, 'scpPeerCount': 4,
                }
                return {**base, **QUORUM} if degrade else base
            if method == 'getBlockByHeight':
                h = params['height']
                return {'height': h, 'hash': f'{h:064x}', 'timestamp': h, 'txCount': 0}
            raise AssertionError('unexpected RPC: ' + method)

        async def metrics(host, **_):
            return {'iterations': 1000, 'within_1s': 1000, 'delayed': 0}

        c.rpc = Mock(call=AsyncMock(side_effect=rpc), metrics=AsyncMock(side_effect=metrics))
        return c

    def sample_bytes(self, at=None):
        row = {**REFERENCE, 'at': self.now if at is None else at}
        return json.dumps([row]).encode('utf-8')

    def proc_result(self, rc=0, out=None, err=b''):
        payload = self.sample_bytes() if out is None and rc == 0 else (out or b'')
        return Mock(returncode=rc, kill=Mock(), wait=AsyncMock(),
                    communicate=AsyncMock(return_value=(payload, err)))

    def failed_events(self, c=None):
        c = self.c if c is None else c
        return [json.loads(r[0]) for r in c.j.db.execute(
            "SELECT detail FROM events WHERE state='observer_export_failed' ORDER BY rowid")]

    def tolerated_events(self, c=None):
        c = self.c if c is None else c
        return [json.loads(r[0]) for r in c.j.db.execute(
            "SELECT detail FROM events WHERE state='observer_export_tolerated' ORDER BY rowid")]

    async def run_monitor_ticks(self, c, tick_plans):
        """Drive ``c.monitor()`` through ``len(tick_plans)`` 15 s ticks.

        Each entry in ``tick_plans`` maps ``host`` to a list of subprocess Mocks
        consumed on that tick; unlisted hosts succeed on their first attempt.
        """
        index = [0]
        queues = {}

        def prepare_tick(i):
            plan = tick_plans[i]
            queues.clear()
            for role in HOSTS:
                target = c.targets[role]['observer_ssh_target']
                queues[target] = list(plan.get(role, [self.proc_result(0)]))

        prepare_tick(0)

        async def fake_ssh(*args, **kwargs):
            target = args[-1]
            if not queues[target]:
                raise AssertionError(f'unexpected extra ssh attempt to {target} on tick {index[0]}')
            return queues[target].pop(0)

        async def tick_sleep(_):
            if c.j.get('status') == 'held' or index[0] + 1 >= len(tick_plans):
                c.closed = True
                return
            index[0] += 1
            self.now += 15
            self.height += 1
            prepare_tick(index[0])

        with (patch('controller.time.time', lambda: self.now),
              patch('controller.asyncio.create_subprocess_exec', side_effect=fake_ssh),
              patch('controller.asyncio.sleep', side_effect=tick_sleep),
              patch('controller.shutil.disk_usage', return_value=Mock(free=10 * GIB))):
            await c.monitor()

    async def test_in_tick_immediate_retry_recovers_and_resets_counters(self):
        host = HOSTS[3]
        del self.c.observer_retry_backoff
        del self.c.observer_sleep
        attempts = [
            self.proc_result(255, err=b'kex_exchange_identification: Connection reset by peer\r\n'),
            self.proc_result(0),
        ]
        with (patch('controller.time.time', lambda: self.now),
              patch('controller.asyncio.create_subprocess_exec', side_effect=attempts) as ssh,
              patch('controller.asyncio.sleep', new_callable=AsyncMock) as sleep):
            records = await self.c.observer(host)
        self.assertEqual(len(records), 1)
        self.assertEqual(ssh.await_count, 2)
        sleep.assert_awaited_once_with(OBSERVER_RETRY_BACKOFF_SECONDS)
        events = self.failed_events()
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0], {
            'host': host, 'attempt': 1, 'returncode': 255,
            'stderr_tail': 'kex_exchange_identification: Connection reset by peer',
            'retry': True, 'consecutive_failures': 1,
            'phase': 'sustained', 'at': START,
        })
        self.assertEqual(self.c.j.get('observer_failures:' + host),
                         {'attempts': 0, 'ticks': 0})

    async def test_ssh_timeout_captures_stderr_retries_and_gates_when_persistent(self):
        host = HOSTS[3]

        def timeout_proc(stderr_bytes):
            pipe = Mock(read=AsyncMock(return_value=stderr_bytes))
            proc = Mock(returncode=None, stderr=pipe,
                        communicate=AsyncMock(side_effect=asyncio.TimeoutError))
            proc.kill = Mock(side_effect=lambda: setattr(proc, 'returncode', -9))
            proc.wait = AsyncMock()
            return proc

        # Transient timeout on attempt 1 recovers on attempt 2.
        t1 = timeout_proc(b'ssh: handshake stalled\n')
        with (patch('controller.time.time', lambda: self.now),
              patch('controller.asyncio.create_subprocess_exec',
                    side_effect=[t1, self.proc_result(0)])):
            records = await self.c.observer(host)
        self.assertEqual(len(records), 1)
        t1.kill.assert_called_once()
        t1.wait.assert_awaited_once()
        self.assertEqual(self.failed_events()[-1]['error'], 'timeout')
        self.assertEqual(self.failed_events()[-1]['stderr_tail'], 'ssh: handshake stalled')

        # Persistent timeout raises Gate with host, returncode and bounded stderr.
        self.c.j.db.execute('DELETE FROM events')
        p1 = timeout_proc(b'hang-1\n')
        p2 = timeout_proc(b'discard-' + b'z' * 505 + b'-hang-2\n')
        with (patch('controller.time.time', lambda: self.now),
              patch('controller.asyncio.create_subprocess_exec', side_effect=[p1, p2])):
            with self.assertRaises(Gate) as caught:
                await self.c.observer(host)
        self.assertIn(f'restricted observer export timed out: {host}, attempt 2, rc=-9',
                      str(caught.exception))
        self.assertIn('-hang-2', str(caught.exception))
        self.assertNotIn('discard-', str(caught.exception))

    async def test_one_missed_tick_is_tolerated_without_falsifying_sample_and_resets(self):
        host = HOSTS[3]
        err = b'ssh: connect to host node4.fresh.internal port 22: Connection reset by peer\n'
        await self.run_monitor_ticks(self.c, [
            # Tick 0 (START): all 5 hosts establish baselines and fresh samples.
            {},
            # Tick 1 (START+15): host fails both in-tick attempts -> tolerated (1/2 ticks).
            {host: [self.proc_result(255, err=err), self.proc_result(255, err=err)]},
            # Tick 2 (START+30): host recovers -> counters reset to 0.
            {},
            # Tick 3 (START+45): another isolated 1-tick outage later also recovers cleanly.
            {host: [self.proc_result(255, err=err), self.proc_result(255, err=err)]},
            # Tick 4 (START+60): clean again.
            {},
        ])
        self.assertEqual(self.c.j.get('status'), 'running')
        self.assertEqual(self.c.fresh, START + 60)
        self.assertEqual(self.c.j.get('observer_failures:' + host),
                         {'attempts': 0, 'ticks': 0})
        tolerated = self.tolerated_events()
        self.assertEqual(len(tolerated), 2)
        self.assertEqual(tolerated[0], {
            'host': host,
            'consecutive_failed_ticks': 1,
            'max_consecutive_failed_ticks': MAX_CONSECUTIVE_OBSERVER_FAILURES,
            'attempts': 2,
            'returncode': 255,
            'stderr_tail': 'ssh: connect to host node4.fresh.internal port 22: Connection reset by peer',
            'last_sample_at': START,
            'phase': 'sustained',
            'at': START + 15,
        })
        self.assertEqual(tolerated[1]['consecutive_failed_ticks'], 1)
        self.assertEqual(tolerated[1]['last_sample_at'], START + 30)
        failed = self.failed_events()
        self.assertEqual([e['consecutive_failures'] for e in failed], [1, 2, 1, 2])

    async def test_tolerated_tick_keeps_prior_sample_timestamp_rather_than_fabricating_one(self):
        host = HOSTS[3]
        await self.run_monitor_ticks(self.c, [
            {},
            {host: [self.proc_result(255, err=b'blip'), self.proc_result(255, err=b'blip')]},
        ])
        self.assertEqual(self.c.j.get('status'), 'running')
        self.assertEqual(self.c.j.get('latest:' + host)['at'], START)
        self.assertEqual(self.c.j.get('latest:' + HOSTS[0])['at'], START + 15)

    async def test_persistent_observer_failure_halts_at_tolerance_bound_with_diagnostics(self):
        host = HOSTS[3]
        big_err = b'dropped-head-' + b'E' * 500 + b' persistent2'
        await self.run_monitor_ticks(self.c, [
            # Tick 0: healthy baseline.
            {},
            # Tick 1: 1st failed tick (tolerated).
            {host: [self.proc_result(255, err=big_err), self.proc_result(255, err=big_err)]},
            # Tick 2: 2nd consecutive failed tick -> exceeds tolerance bound, raises Gate -> held.
            {host: [self.proc_result(255, err=big_err), self.proc_result(255, err=big_err)]},
            # Tick 3: never reached because Tick 2 halts.
            {},
        ])
        self.assertEqual(self.c.j.get('status'), 'held')
        reason = self.c.j.get('reason')
        self.assertIn(host, reason)
        self.assertIn(f'consecutive_ticks={MAX_CONSECUTIVE_OBSERVER_FAILURES}', reason)
        self.assertIn('rc=255', reason)
        self.assertIn('persistent2', reason)
        self.assertNotIn('dropped-head-', reason)
        self.assertEqual(len(self.tolerated_events()), 1)
        failed = self.failed_events()
        self.assertEqual(len(failed), 4)
        self.assertEqual([e['consecutive_failures'] for e in failed], [1, 2, 3, 4])
        self.assertEqual(len(failed[-1]['stderr_tail'].encode('utf-8')),
                         OBSERVER_STDERR_MAX_BYTES)

    async def test_failure_before_initial_baseline_or_breaking_quorum_halts_immediately(self):
        # 1. No baseline yet: first tick fails closed after in-tick retry (no missed-tick pass).
        first = self.make_controller()
        await self.run_monitor_ticks(first, [
            {HOSTS[3]: [self.proc_result(255, err=b'bad key'),
                        self.proc_result(255, err=b'bad key')]},
        ])
        self.assertEqual(first.j.get('status'), 'held')
        self.assertIn(HOSTS[3], first.j.get('reason'))
        self.assertIn('rc=255', first.j.get('reason'))
        self.assertIn('bad key', first.j.get('reason'))
        self.assertEqual(self.tolerated_events(first), [])

        # 2. Simultaneous failures on 2 hosts break 4-of-5 quorum on the first failed tick.
        await self.run_monitor_ticks(self.c, [
            {},
            {
                HOSTS[1]: [self.proc_result(255, err=b'n2 reset'),
                           self.proc_result(255, err=b'n2 reset')],
                HOSTS[3]: [self.proc_result(1, err=b'n4 wrapper failed'),
                           self.proc_result(1, err=b'n4 wrapper failed')],
            },
        ])
        self.assertEqual(self.c.j.get('status'), 'held')
        reason = self.c.j.get('reason')
        self.assertIn(HOSTS[1], reason)
        self.assertIn('rc=255', reason)
        self.assertIn('n2 reset', reason)
        self.assertIn(HOSTS[3], reason)
        self.assertIn('rc=1', reason)
        self.assertIn('n4 wrapper failed', reason)
        self.assertEqual(self.tolerated_events(), [])

    async def test_malformed_zero_exit_output_journals_diagnostics_and_halts_without_tolerance(self):
        host = HOSTS[2]
        await self.run_monitor_ticks(self.c, [
            {},
            {host: [self.proc_result(0, out=b'{truncated', err=b'wrapper warning\n')]},
        ])
        self.assertEqual(self.c.j.get('status'), 'held')
        reason = self.c.j.get('reason')
        self.assertIn(f'invalid observer JSON: {host}', reason)
        self.assertIn('rc=0', reason)
        self.assertIn('wrapper warning', reason)
        self.assertEqual(self.tolerated_events(), [])
        events = self.failed_events()
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0]['error'], 'invalid_json')
        self.assertEqual(events[0]['returncode'], 0)
        self.assertEqual(events[0]['stderr_tail'], 'wrapper warning')

    async def test_active_fault_step_preserves_expected_down_behavior_without_retries(self):
        c = self.make_controller(degrade=True)
        c.j.set('active_phase', 'degrade')
        named = HOSTS[0]  # D1 targets n1 (seed.botho.io)
        self.now = step_at('D1', 'fault_start') - 15
        await self.run_monitor_ticks(c, [
            # Pre-D1 baseline tick.
            {},
            # Inside D1: named host fails repeatedly (1 SSH attempt per tick, no retry backoff)
            # across 3 consecutive ticks while Campaign continues unhindered.
            {named: [self.proc_result(255, err=b'Connection refused')]},
            {named: [self.proc_result(255, err=b'Connection refused')]},
            {named: [self.proc_result(255, err=b'Connection refused')]},
        ])
        self.assertEqual(c.j.get('status'), 'running')
        c.observer_sleep.assert_not_awaited()
        self.assertEqual(self.tolerated_events(c), [])
        failed = self.failed_events(c)
        self.assertEqual(len(failed), 3)
        self.assertTrue(all(e['expected_down'] is True and e['step'] == 'D1'
                            and e['retry'] is False and e['consecutive_failures'] == 0
                            for e in failed))
        unreachable = [json.loads(r[0]) for r in c.j.db.execute(
            "SELECT detail FROM events WHERE state='expected_down_unreachable' ORDER BY rowid")]
        self.assertEqual(len(unreachable), 3)
        self.assertTrue(all(u['host'] == named and u['step'] == 'D1'
                            and 'rc=255' in u['error'] and 'Connection refused' in u['error']
                            for u in unreachable))

        # Meanwhile, if an unnamed live host ALSO fails both attempts during D1,
        # observation drops below 4-of-5 quorum and halts immediately.
        self.now += 15
        c.closed = False
        await self.run_monitor_ticks(c, [
            {
                named: [self.proc_result(255, err=b'Connection refused')],
                HOSTS[1]: [self.proc_result(255, err=b'unexpected n2 loss'),
                           self.proc_result(255, err=b'unexpected n2 loss')],
            },
        ])
        self.assertEqual(c.j.get('status'), 'held')
        self.assertIn(HOSTS[1], c.j.get('reason'))
        self.assertIn('unexpected n2 loss', c.j.get('reason'))


if __name__ == '__main__':
    unittest.main()
