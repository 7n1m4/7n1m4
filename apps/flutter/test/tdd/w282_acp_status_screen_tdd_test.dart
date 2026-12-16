// SPDX-License-Identifier: MIT
// W282 TDD sweep for AcpStatusScreen: statusStream toggles, _compactJson
// (list/nested/long truncation), DaemonClientException + generic errors on
// send/list paths, empty-input validation, and permission actions. All via
// a local fake client (no transport, no daemon); controllers closed in tearDown.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/modules/acp_status_screen.dart';

const String kGeneric = 'Connection failed. Check the daemon and retry.';

class _FakeAcpClient extends DaemonClient {
  _FakeAcpClient()
      : super(transportFactory: () => throw StateError('no transport'));

  final StreamController<DaemonStatus> _statusCtrl =
      StreamController<DaemonStatus>.broadcast(sync: true);
  final List<void Function(AcpEventData)> _permListeners = [];
  DaemonStatus _state =
      const DaemonStatus(state: DaemonConnectionState.connected);

  // Scriptable results / errors.
  List<Map<String, dynamic>> agentsResult = const [];
  Object? agentsError;
  int agentsCalls = 0;

  List<Map<String, dynamic>> sessionsResult = const [];
  Object? sessionsError;
  final List<({String command, List<String> args})> sessionsCalls = [];

  Map<String, dynamic> runResult = const {};
  Object? runError;
  final List<({String command, String prompt, List<String> args, String policy})>
      runCalls = [];

  Map<String, dynamic> createResult = const {};
  Object? createError;
  final List<({String command, List<String> args, String policy})> createCalls = [];

  bool cancelResult = true;
  Object? cancelError;
  final List<({String sessionId, String? command})> cancelCalls = [];

  Map<String, dynamic> promptResult = const {};
  Object? promptError;
  final List<({String? sessionId, String prompt, String policy})> promptCalls = [];

  bool answerOk = true;
  Object? answerError;
  final List<({String requestId, String decision})> answerCalls = [];

  @override
  Stream<DaemonStatus> get statusStream => _statusCtrl.stream;

  @override
  DaemonStatus get snapshot => _state;

  @override
  void Function() onAcpPermission(void Function(AcpEventData) listener) {
    _permListeners.add(listener);
    return () => _permListeners.remove(listener);
  }

  void emitStatus(DaemonConnectionState s) {
    _state = DaemonStatus(state: s);
    _statusCtrl.add(_state);
  }

  void emitPermission(AcpEventData d) {
    for (final l in _permListeners.toList()) {
      l(d);
    }
  }

  @override
  Future<List<Map<String, dynamic>>> acpListAgents() async {
    agentsCalls++;
    final e = agentsError;
    if (e != null) throw e;
    return agentsResult;
  }

  @override
  Future<List<Map<String, dynamic>>> acpListSessions({
    required String command,
    List<String> args = const [],
    Map<String, String>? env,
  }) async {
    sessionsCalls.add((command: command, args: args));
    final e = sessionsError;
    if (e != null) throw e;
    return sessionsResult;
  }

  @override
  Future<Map<String, dynamic>> acpRun({
    required String command,
    required String prompt,
    List<String> args = const [],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    runCalls.add((command: command, prompt: prompt, args: args, policy: permissionPolicy));
    final e = runError;
    if (e != null) throw e;
    return runResult;
  }

  @override
  Future<Map<String, dynamic>> acpCreateSession({
    required String command,
    List<String> args = const [],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    createCalls.add((command: command, args: args, policy: permissionPolicy));
    final e = createError;
    if (e != null) throw e;
    return createResult;
  }

  @override
  Future<bool> acpCancel({
    required String sessionId,
    String? command,
    List<String> args = const [],
    Map<String, String>? env,
    String? cwd,
  }) async {
    cancelCalls.add((sessionId: sessionId, command: command));
    final e = cancelError;
    if (e != null) throw e;
    return cancelResult;
  }

  @override
  Future<Map<String, dynamic>> acpPrompt({
    String? command,
    String? sessionId,
    required String prompt,
    List<String> args = const [],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    promptCalls.add((sessionId: sessionId, prompt: prompt, policy: permissionPolicy));
    final e = promptError;
    if (e != null) throw e;
    return promptResult;
  }

  @override
  Future<AcpAnswerPermissionResult> acpAnswerPermission({
    required String requestId,
    required String decision,
  }) async {
    answerCalls.add((requestId: requestId, decision: decision));
    final e = answerError;
    if (e != null) throw e;
    return AcpAnswerPermissionResult(ok: answerOk, requestId: requestId, decision: decision);
  }

  @override
  void dispose() {
    _statusCtrl.close();
    super.dispose();
  }
}

AcpEventData _perm({
  String? requestId = 'r1',
  Object? toolCall,
  List<Map<String, dynamic>>? options,
}) {
  return AcpEventData(
    kind: 'permission',
    sessionId: 's1',
    seq: 1,
    tsMs: 1700000000000,
    requestId: requestId,
    toolCall: toolCall ??
        <String, dynamic>{
          'title': 'edit_file',
          'kind': 'edit',
          'rawInput': <String, dynamic>{'path': 'lib/main.dart'},
        },
    options: options ??
        <Map<String, dynamic>>[
          {'optionId': 'allow_once', 'name': 'Allow once', 'kind': 'allow_once'},
          {'optionId': 'reject_once', 'name': 'Reject once', 'kind': 'reject_once'},
        ],
  );
}

Future<_FakeAcpClient> _pumpScreen(WidgetTester tester, _FakeAcpClient client) async {
  addTearDown(client.dispose);
  final view = tester.view;
  view.physicalSize = const Size(1200, 14000);
  view.devicePixelRatio = 1;
  addTearDown(view.resetPhysicalSize);
  addTearDown(view.resetDevicePixelRatio);
  await tester.pumpWidget(MaterialApp(home: AcpStatusScreen(client: client)));
  await tester.pump();
  await tester.pump();
  return client;
}

String _fieldText(WidgetTester tester, int index) =>
    tester.widget<TextField>(find.byType(TextField).at(index)).controller!.text;

void main() {
  group('agents loading', () {
    testWidgets('empty agents shows notice', (tester) async {
      await _pumpScreen(tester, _FakeAcpClient());
      expect(find.text('No ACP agent is registered on the daemon.'), findsOneWidget);
    });

    testWidgets('agents render with name/id and description fallbacks', (tester) async {
      final c = _FakeAcpClient()
        ..agentsResult = [
          {'name': 'Claude', 'description': 'code agent'},
          {'id': 'fallback-id'},
        ];
      await _pumpScreen(tester, c);
      expect(find.text('Claude'), findsOneWidget);
      expect(find.text('code agent'), findsOneWidget);
      expect(find.text('fallback-id'), findsOneWidget);
    });

    testWidgets('rpc_not_implemented shows daemon message verbatim', (tester) async {
      final c = _FakeAcpClient()
        ..agentsError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'ACP agent registry is not wired on this daemon.',
          code: 'rpc_not_implemented',
        );
      await _pumpScreen(tester, c);
      expect(find.text('ACP agent registry is not wired on this daemon.'), findsOneWidget);
    });

    testWidgets('DaemonClientException timeout is sanitized', (tester) async {
      final c = _FakeAcpClient()
        ..agentsError = const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'timed out after 15s token=secret123',
          code: 'rpc_error',
        );
      await _pumpScreen(tester, c);
      expect(find.text('The daemon did not respond in time. Please retry.'), findsOneWidget);
      expect(find.textContaining('secret123'), findsNothing);
    });

    testWidgets('generic error on list agents shows generic text', (tester) async {
      final c = _FakeAcpClient()..agentsError = StateError('socket exploded');
      await _pumpScreen(tester, c);
      expect(find.text(kGeneric), findsOneWidget);
    });

    testWidgets('Reload FAB re-runs list agents', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      expect(c.agentsCalls, 1);
      c.agentsResult = [
        {'name': 'Reloaded Agent'}
      ];
      await tester.tap(find.text('Reload'));
      await tester.pump();
      await tester.pump();
      expect(c.agentsCalls, 2);
      expect(find.text('Reloaded Agent'), findsOneWidget);
    });
  });

  group('statusStream updates', () {
    testWidgets('disconnect pauses permission answers, reconnect re-enables', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      // Connected: buttons enabled.
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Allow once')).onPressed,
        isNotNull,
      );
      c.emitStatus(DaemonConnectionState.reconnecting);
      await tester.pump();
      expect(find.text('Reconnecting — answers are paused.'), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Allow once')).onPressed,
        isNull,
      );
      expect(
        tester.widget<OutlinedButton>(find.widgetWithText(OutlinedButton, 'Allow for session')).onPressed,
        isNull,
      );
      expect(
        tester.widget<TextButton>(find.widgetWithText(TextButton, 'Reject')).onPressed,
        isNull,
      );
      // Lifecycle buttons also gated on _connected.
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Load session')).onPressed,
        isNull,
      );

      c.emitStatus(DaemonConnectionState.connected);
      await tester.pump();
      expect(find.text('Reconnecting — answers are paused.'), findsNothing);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Allow once')).onPressed,
        isNotNull,
      );
    });

    testWidgets('initial disconnected snapshot disables lifecycle buttons', (tester) async {
      final c = _FakeAcpClient()..emitStatus(DaemonConnectionState.disconnected);
      // emitStatus before pump sets _state; the screen reads snapshot in initState.
      await _pumpScreen(tester, c);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Prompt session')).onPressed,
        isNull,
      );
      c.emitStatus(DaemonConnectionState.connected);
      await tester.pump();
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Prompt session')).onPressed,
        isNotNull,
      );
    });
  });

  group('_compactJson and tool rendering', () {
    testWidgets('list rawInput renders compact list', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: {
        'title': 'run',
        'rawInput': [1, 'a', true, null],
      }));
      await tester.pump();
      expect(find.text('[1,"a",true,null]'), findsOneWidget);
    });

    testWidgets('nested map/list rawInput escapes quotes and backslashes', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: {
        'title': 'edit',
        'rawInput': {
          'a': [1, 2],
          'b': {'c': 'x"y\\z'},
        },
      }));
      await tester.pump();
      expect(find.text(r'{"a":[1,2],"b":{"c":"x\"y\\z"}}'), findsOneWidget);
    });

    testWidgets('long string rawInput truncated to 500 chars plus ellipsis', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: {'title': 't', 'rawInput': 'a' * 600}));
      await tester.pump();
      expect(find.text('${'a' * 500}…'), findsOneWidget);
      expect(find.text('a' * 600), findsNothing);
    });

    testWidgets('long non-string rawInput truncated after compacting', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      final long = 'b' * 600;
      c.emitPermission(_perm(toolCall: {
        'title': 't',
        'rawInput': {'k': long},
      }));
      await tester.pump();
      // compact: {"k":"bbb..."} -> first 500 chars + ellipsis
      final compact = '{"k":"$long"}';
      expect(find.text('${compact.substring(0, 500)}…'), findsOneWidget);
    });

    testWidgets('empty string rawInput renders nothing extra', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: {'title': 't', 'rawInput': ''}));
      await tester.pump();
      expect(find.text('t'), findsOneWidget);
      // find.text('') also matches empty EditableTexts, so scope to Text.
      expect(
        find.byWidgetPredicate(
          (w) => w is Text && w.data == '',
          description: 'empty Text widget',
        ),
        findsNothing,
      );
    });

    testWidgets('non-map toolCall falls back to Tool call title, no kind/raw', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: 'weird'));
      await tester.pump();
      expect(find.text('Tool call'), findsOneWidget);
      expect(find.textContaining('kind:'), findsNothing);
      expect(find.text('Session s1 · request r1'), findsOneWidget);
    });

    testWidgets('name fallback used when title empty, empty kind omitted', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(toolCall: {'title': '', 'name': 'run_cmd', 'kind': ''}));
      await tester.pump();
      expect(find.text('run_cmd'), findsOneWidget);
      expect(find.textContaining('kind:'), findsNothing);
    });

    testWidgets('second queued permission shows Queued label', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(requestId: 'r1'));
      c.emitPermission(_perm(requestId: 'r2'));
      await tester.pump();
      expect(find.text('Pending permissions (2)'), findsOneWidget);
      expect(find.text('The agent is paused waiting for your decision.'), findsOneWidget);
      expect(find.text('Queued.'), findsOneWidget);
      // Both queued cards render the same options line.
      expect(find.text('Agent options: "Allow once", "Reject once"'), findsNWidgets(2));
    });

    testWidgets('null/empty requestId events are ignored', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm(requestId: null));
      c.emitPermission(_perm(requestId: ''));
      await tester.pump();
      expect(find.textContaining('Pending permissions'), findsNothing);
    });

    testWidgets('null options disables allows but keeps Reject', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      // _perm(options: null) falls back to defaults; build null explicitly.
      c.emitPermission(const AcpEventData(
        kind: 'permission',
        sessionId: 's1',
        seq: 1,
        tsMs: 1700000000000,
        requestId: 'r1',
        toolCall: <String, dynamic>{
          'title': 'edit_file',
          'kind': 'edit',
          'rawInput': <String, dynamic>{'path': 'lib/main.dart'},
        },
        options: null,
      ));
      await tester.pump();
      expect(find.text('No one-time approval offered. Only Reject is available.'), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Allow once')).onPressed,
        isNull,
      );
      expect(
        tester.widget<TextButton>(find.widgetWithText(TextButton, 'Reject')).onPressed,
        isNotNull,
      );
    });
  });

  group('permission actions', () {
    testWidgets('allow_session success sets session status text', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      await tester.tap(find.widgetWithText(OutlinedButton, 'Allow for session'));
      await tester.pump();
      await tester.pump();
      expect(c.answerCalls, hasLength(1));
      expect(c.answerCalls.single.requestId, 'r1');
      expect(c.answerCalls.single.decision, 'allow_session');
      expect(find.text('Allowed edit_file for this session.'), findsOneWidget);
      expect(find.textContaining('Pending permissions'), findsNothing);
    });

    testWidgets('daemon not-ok data keeps card with retry error', (tester) async {
      final c = _FakeAcpClient()..answerOk = false;
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
      await tester.pump();
      await tester.pump();
      expect(find.text('Pending permissions (1)'), findsOneWidget);
      expect(find.text('The daemon did not accept this answer. Please retry.'), findsOneWidget);
      // Buttons re-enabled after finally clears busy.
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Allow once')).onPressed,
        isNotNull,
      );
    });

    testWidgets('DaemonClientException no-pending removes card with notice', (tester) async {
      final c = _FakeAcpClient()
        ..answerError = const DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: 'no pending permission request with id r1',
          code: 'rpc_error',
        );
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
      await tester.pump();
      await tester.pump();
      expect(find.textContaining('Pending permissions'), findsNothing);
      expect(find.text('That request was already answered or timed out.'), findsOneWidget);
    });

    testWidgets('DaemonClientException other keeps card with sanitized error', (tester) async {
      final c = _FakeAcpClient()
        ..answerError = const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'slow',
          code: 'rpc_error',
        );
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      await tester.tap(find.widgetWithText(TextButton, 'Reject'));
      await tester.pump();
      await tester.pump();
      expect(c.answerCalls.single.decision, 'reject');
      expect(find.text('Pending permissions (1)'), findsOneWidget);
      expect(find.text('The daemon did not respond in time. Please retry.'), findsOneWidget);
    });

    testWidgets('generic error answering permission keeps card with generic text', (tester) async {
      final c = _FakeAcpClient()..answerError = StateError('boom');
      await _pumpScreen(tester, c);
      c.emitPermission(_perm());
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Allow once'));
      await tester.pump();
      await tester.pump();
      expect(find.text('Pending permissions (1)'), findsOneWidget);
      expect(find.text(kGeneric), findsOneWidget);
    });
  });

  group('list sessions validation and errors', () {
    testWidgets('empty command blocks list sessions, no RPC', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.tap(find.widgetWithText(FilledButton, 'List sessions'));
      await tester.pump();
      expect(find.text('Enter the agent command first.'), findsOneWidget);
      expect(c.sessionsCalls, isEmpty);
    });

    testWidgets('whitespace-only command blocks list sessions', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), '   ');
      await tester.tap(find.widgetWithText(FilledButton, 'List sessions'));
      await tester.pump();
      expect(find.text('Enter the agent command first.'), findsOneWidget);
      expect(c.sessionsCalls, isEmpty);
    });

    testWidgets('list sessions success renders titles, id fallback, status, splits args', (tester) async {
      final c = _FakeAcpClient()
        ..sessionsResult = [
          {'title': 'My Session', 'cwd': '/work/a'},
          {'sessionId': 'sess-2', 'cwd': '/work/b'},
        ];
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(1), '  --flag   v  ');
      await tester.tap(find.widgetWithText(FilledButton, 'List sessions'));
      await tester.pump();
      await tester.pump();
      expect(c.sessionsCalls.single.command, 'agent-x');
      expect(c.sessionsCalls.single.args, ['--flag', 'v']);
      expect(find.text('2 session(s) reported by agent-x.'), findsOneWidget);
      expect(find.text('My Session'), findsOneWidget);
      expect(find.text('sess-2'), findsOneWidget);
      expect(find.text('/work/a'), findsOneWidget);
    });

    testWidgets('list sessions generic error shows generic text and clears loading', (tester) async {
      final c = _FakeAcpClient()..sessionsError = StateError('spawn failed');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.tap(find.widgetWithText(FilledButton, 'List sessions'));
      await tester.pump();
      await tester.pump();
      expect(find.text(kGeneric), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'List sessions')).onPressed,
        isNotNull,
      );
    });

    testWidgets('list sessions DaemonClientException timeout sanitized', (tester) async {
      final c = _FakeAcpClient()
        ..sessionsError = const DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'slow token=abc',
        );
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.tap(find.widgetWithText(FilledButton, 'List sessions'));
      await tester.pump();
      await tester.pump();
      expect(find.text('The daemon did not respond in time. Please retry.'), findsOneWidget);
    });
  });

  group('run validation, results, errors', () {
    testWidgets('empty command blocks run', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(2), 'hello');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      expect(find.text('Enter the agent command first.'), findsOneWidget);
      expect(c.runCalls, isEmpty);
    });

    testWidgets('empty/whitespace prompt blocks run', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), '   ');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      expect(find.text('Enter a prompt first.'), findsOneWidget);
      expect(c.runCalls, isEmpty);
    });

    testWidgets('run success prefers finalText and passes args/policy', (tester) async {
      final c = _FakeAcpClient()..runResult = {'finalText': 'done!', 'stopReason': 'end_turn'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(1), '--a b');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.text('Ask me'));
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(c.runCalls.single.args, ['--a', 'b']);
      expect(c.runCalls.single.policy, 'prompt');
      expect(find.text('done!'), findsOneWidget);
    });

    testWidgets('run success falls back to stopReason', (tester) async {
      final c = _FakeAcpClient()..runResult = {'stopReason': 'max_turns'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(find.text('max_turns'), findsOneWidget);
    });

    testWidgets('run success with empty result shows map string', (tester) async {
      final c = _FakeAcpClient()..runResult = {};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(find.text('{}'), findsOneWidget);
    });

    testWidgets('run generic error shows generic text, button re-enabled', (tester) async {
      final c = _FakeAcpClient()..runError = StateError('spawn died');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(find.text(kGeneric), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Run')).onPressed,
        isNotNull,
      );
    });

    testWidgets('run DaemonClientException timeout sanitized', (tester) async {
      final c = _FakeAcpClient()
        ..runError = const DaemonClientException(kind: DaemonFailureKind.timeout, message: 'x');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(find.text('The daemon did not respond in time. Please retry.'), findsOneWidget);
    });

    testWidgets('permission policy Auto-all is forwarded', (tester) async {
      final c = _FakeAcpClient()..runResult = {'finalText': 'ok'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.text('Auto-all'));
      await tester.pump();
      await tester.tap(find.widgetWithText(FilledButton, 'Run'));
      await tester.pump();
      await tester.pump();
      expect(c.runCalls.single.policy, 'auto-all');
    });
  });

  group('create session', () {
    testWidgets('empty command blocks create', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.tap(find.widgetWithText(FilledButton, 'Create session'));
      await tester.pump();
      expect(find.text('Enter the agent command first.'), findsOneWidget);
      expect(c.createCalls, isEmpty);
    });

    testWidgets('create success fills session id field and shows id', (tester) async {
      final c = _FakeAcpClient()..createResult = {'sessionId': 'new-sess-9'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.tap(find.widgetWithText(FilledButton, 'Create session'));
      await tester.pump();
      await tester.pump();
      // The id shows both in the session-id field and in the status text.
      expect(find.text('new-sess-9'), findsNWidgets(2));
      expect(_fieldText(tester, 3), 'new-sess-9');
    });

    testWidgets('create success without sessionId shows map string', (tester) async {
      final c = _FakeAcpClient()..createResult = {'ok': true};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.tap(find.widgetWithText(FilledButton, 'Create session'));
      await tester.pump();
      await tester.pump();
      expect(find.text('{ok: true}'), findsWidgets);
    });

    testWidgets('create generic error shows generic text', (tester) async {
      final c = _FakeAcpClient()..createError = StateError('nope');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.tap(find.widgetWithText(FilledButton, 'Create session'));
      await tester.pump();
      await tester.pump();
      expect(find.text(kGeneric), findsOneWidget);
      expect(
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Create session')).onPressed,
        isNotNull,
      );
    });
  });

  group('cancel', () {
    testWidgets('empty session id blocks cancel', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.tap(find.widgetWithText(FilledButton, 'Cancel'));
      await tester.pump();
      expect(find.text('Enter a session id first.'), findsOneWidget);
      expect(c.cancelCalls, isEmpty);
    });

    testWidgets('cancel acknowledged with command forwarded', (tester) async {
      final c = _FakeAcpClient()..cancelResult = true;
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(0), 'agent-x');
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.tap(find.widgetWithText(FilledButton, 'Cancel'));
      await tester.pump();
      await tester.pump();
      expect(c.cancelCalls.single.sessionId, 's1');
      expect(c.cancelCalls.single.command, 'agent-x');
      expect(find.text('Cancelled s1.'), findsOneWidget);
    });

    testWidgets('cancel without command forwards null command', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.tap(find.widgetWithText(FilledButton, 'Cancel'));
      await tester.pump();
      await tester.pump();
      expect(c.cancelCalls.single.command, isNull);
    });

    testWidgets('cancel not acknowledged text', (tester) async {
      final c = _FakeAcpClient()..cancelResult = false;
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.tap(find.widgetWithText(FilledButton, 'Cancel'));
      await tester.pump();
      await tester.pump();
      expect(find.text('Cancel not acknowledged.'), findsOneWidget);
    });

    testWidgets('cancel generic error shows generic text', (tester) async {
      final c = _FakeAcpClient()..cancelError = StateError('gone');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.tap(find.widgetWithText(FilledButton, 'Cancel'));
      await tester.pump();
      await tester.pump();
      expect(find.text(kGeneric), findsOneWidget);
    });
  });

  group('prompt existing session', () {
    testWidgets('empty session id blocks prompt session', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(2), 'hi');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      expect(find.text('Enter a session id first.'), findsOneWidget);
      expect(c.promptCalls, isEmpty);
    });

    testWidgets('empty prompt blocks prompt session', (tester) async {
      final c = _FakeAcpClient();
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      expect(find.text('Enter a prompt first.'), findsOneWidget);
      expect(c.promptCalls, isEmpty);
    });

    testWidgets('prompt session success prefers finalText', (tester) async {
      final c = _FakeAcpClient()..promptResult = {'finalText': 'answer', 'stopReason': 'end_turn'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.enterText(find.byType(TextField).at(2), 'question');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      await tester.pump();
      expect(c.promptCalls.single.sessionId, 's1');
      expect(c.promptCalls.single.prompt, 'question');
      expect(find.text('answer'), findsOneWidget);
    });

    testWidgets('prompt session falls back to stopReason then map string', (tester) async {
      final c = _FakeAcpClient()..promptResult = {'stopReason': 'cancelled'};
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.enterText(find.byType(TextField).at(2), 'q');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      await tester.pump();
      expect(find.text('cancelled'), findsOneWidget);

      final c2 = _FakeAcpClient()..promptResult = {};
      await _pumpScreen(tester, c2);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.enterText(find.byType(TextField).at(2), 'q');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      await tester.pump();
      expect(find.text('{}'), findsWidgets);
    });

    testWidgets('prompt session generic error shows generic text', (tester) async {
      final c = _FakeAcpClient()..promptError = StateError('dead');
      await _pumpScreen(tester, c);
      await tester.enterText(find.byType(TextField).at(3), 's1');
      await tester.enterText(find.byType(TextField).at(2), 'q');
      await tester.tap(find.widgetWithText(FilledButton, 'Prompt session'));
      await tester.pump();
      await tester.pump();
      expect(find.text(kGeneric), findsOneWidget);
    });
  });
}
