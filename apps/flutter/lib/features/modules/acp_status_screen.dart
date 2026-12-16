// SPDX-License-Identifier: MIT

// ACP (Agent Client Protocol) status surface. `acp.list_agents` reads the
// daemon's persistent agent registry (acp.json); a missing registry reads as
// an empty list. Sessions created on the daemon stay live in its ACP
// registry for later prompts, and `acp.list_sessions` asks the named agent
// command directly, so it is only run on request. Permission requests from
// turns started here arrive on the typed `acp.event` topic and are answered
// from the pending-permissions queue at the top of this screen.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

class AcpStatusScreen extends StatefulWidget {
  const AcpStatusScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<AcpStatusScreen> createState() => _AcpStatusScreenState();
}

class _AcpStatusScreenState extends State<AcpStatusScreen> {
  final TextEditingController _command = TextEditingController();
  final TextEditingController _args = TextEditingController();
  final TextEditingController _prompt = TextEditingController();
  final TextEditingController _sessionId = TextEditingController();
  final TextEditingController _modeId = TextEditingController();
  final TextEditingController _configId = TextEditingController();
  final TextEditingController _configValue = TextEditingController();
  bool _configAsBool = false;

  List<Map<String, dynamic>> _agents = const <Map<String, dynamic>>[];
  List<Map<String, dynamic>> _sessions = const <Map<String, dynamic>>[];
  bool _loading = true;
  bool _sessionsLoading = false;
  bool _running = false;
  String? _error;
  String? _sessionsError;
  String? _status;
  String? _runError;
  String? _runResult;
  bool _promptingSession = false;
  String? _promptSessionError;
  String? _promptSessionResult;
  bool _creating = false;
  bool _cancelling = false;
  String? _createResult;
  String? _cancelResult;
  final Set<String> _lifecycleBusy = <String>{};
  String? _lifecycleError;
  String? _lifecycleResult;
  String _permissionPolicy = 'prompt';
  static const int _maxRecentUpdates = 20;

  final List<AcpEventData> _pendingPermissions = <AcpEventData>[];
  final List<AcpEventData> _recentUpdates = <AcpEventData>[];
  final Map<String, String> _permissionErrors = <String, String>{};
  final Set<String> _answeringIds = <String>{};
  late final void Function() _unsubscribePermission;
  late final void Function() _unsubscribeUpdate;
  late final StreamSubscription<DaemonStatus> _statusSub;
  bool _connected = false;

  @override
  void initState() {
    super.initState();
    _connected =
        widget.client.snapshot.state == DaemonConnectionState.connected;
    _statusSub = widget.client.statusStream.listen((status) {
      if (!mounted) return;
      setState(() {
        _connected = status.state == DaemonConnectionState.connected;
      });
    });
    _unsubscribePermission = widget.client.onAcpPermission(_onPermissionEvent);
    _unsubscribeUpdate = widget.client.onAcpUpdate(_onUpdateEvent);
    unawaited(_loadAgents());
  }

  void _onPermissionEvent(AcpEventData data) {
    if (!mounted) return;
    final requestId = data.requestId;
    if (requestId == null ||
        requestId.isEmpty ||
        _pendingPermissions.any((p) => p.requestId == requestId)) {
      return;
    }
    setState(() => _pendingPermissions.add(data));
  }

  void _onUpdateEvent(AcpEventData data) {
    if (!mounted) return;
    setState(() {
      _recentUpdates.insert(0, data);
      if (_recentUpdates.length > _maxRecentUpdates) {
        _recentUpdates.removeLast();
      }
    });
  }

  Widget _updateTile(AcpEventData data, int index) {
    final kind = (data.updateKind != null && data.updateKind!.isNotEmpty)
        ? data.updateKind!
        : 'update';
    final text = data.text;
    final summary = text != null && text.isNotEmpty ? '$kind: $text' : kind;
    return Card(
      key: ValueKey<String>('acp-update-$index'),
      margin: const EdgeInsets.symmetric(vertical: 4),
      child: ListTile(
        dense: true,
        leading: const Icon(Icons.bolt_outlined),
        title: Text(summary),
        subtitle: Text('Session ${data.sessionId}'),
      ),
    );
  }

  String _toolTitle(AcpEventData data) {
    final toolCall = data.toolCall;
    if (toolCall is Map) {
      for (final key in <String>['title', 'name']) {
        final value = toolCall[key];
        if (value is String && value.isNotEmpty) return value;
      }
    }
    return 'Tool call';
  }

  String? _toolKind(AcpEventData data) {
    final toolCall = data.toolCall;
    if (toolCall is Map) {
      final kind = toolCall['kind'];
      if (kind is String && kind.isNotEmpty) return kind;
    }
    return null;
  }

  String? _toolRawInput(AcpEventData data) {
    final toolCall = data.toolCall;
    if (toolCall is Map && toolCall['rawInput'] != null) {
      var text = toolCall['rawInput'] is String
          ? toolCall['rawInput'] as String
          : _compactJson(toolCall['rawInput']);
      if (text.length > 500) text = '${text.substring(0, 500)}…';
      return text.isNotEmpty ? text : null;
    }
    return null;
  }

  String _compactJson(Object? value) {
    if (value is Map) {
      return '{${value.entries.map((e) => '"${e.key}":${_compactJson(e.value)}').join(',')}}';
    }
    if (value is List) {
      return '[${value.map(_compactJson).join(',')}]';
    }
    if (value is String) {
      return '"${value.replaceAll(r'\', r'\\').replaceAll('"', r'\"')}"';
    }
    return '$value';
  }

  Future<void> _answerPermission(AcpEventData data, String decision) async {
    final requestId = data.requestId!;
    if (!_answeringIds.add(requestId)) return;
    setState(() {
      _permissionErrors.remove(requestId);
    });
    try {
      final result = await widget.client.acpAnswerPermission(
        requestId: requestId,
        decision: decision,
      );
      if (!mounted) return;
      if (!result.ok) {
        setState(() {
          _permissionErrors[requestId] =
              'The daemon did not accept this answer. Please retry.';
        });
        return;
      }
      setState(() {
        _pendingPermissions.removeWhere((p) => p.requestId == requestId);
        _permissionErrors.remove(requestId);
        _status = decision == 'reject'
            ? 'Rejected ${_toolTitle(data)}.'
            : decision == 'allow_session'
            ? 'Allowed ${_toolTitle(data)} for this session.'
            : 'Allowed ${_toolTitle(data)} once.';
      });
    } on DaemonClientException catch (error) {
      if (!mounted) return;
      if (error.message.contains('no pending permission request')) {
        setState(() {
          _pendingPermissions.removeWhere((p) => p.requestId == requestId);
          _permissionErrors.remove(requestId);
          _status = 'That request was already answered or timed out.';
        });
      } else {
        setState(() {
          _permissionErrors[requestId] = userSafeConnectionError(
            error,
            context: 'acp.answer_permission',
          );
        });
      }
    } on Object catch (error) {
      if (!mounted) return;
      setState(() {
        _permissionErrors[requestId] = userSafeConnectionError(
          error,
          context: 'acp.answer_permission',
        );
      });
    } finally {
      if (mounted) setState(() => _answeringIds.remove(requestId));
    }
  }

  Widget _pendingPermissionCard(AcpEventData data, int index) {
    final requestId = data.requestId!;
    final busy = _answeringIds.contains(requestId) || !_connected;
    final kind = _toolKind(data);
    final rawInput = _toolRawInput(data);
    final optionNames = (data.options ?? const <Map<String, dynamic>>[])
        .map((o) => o['name'])
        .whereType<String>()
        .where((n) => n.isNotEmpty)
        .toList(growable: false);
    // The daemon cancels an approval whose options offer no allow_once,
    // so the Allow actions stay visible but disabled; Reject still ends it.
    final allowDisabled =
        !(data.options ?? const <Map<String, dynamic>>[]).any(
          (o) => o['kind'] == 'allow_once',
        );
    final error = _permissionErrors[requestId];
    return Card(
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Text(
              _toolTitle(data),
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            const SizedBox(height: 4),
            Text(
              'Session ${data.sessionId}'
              '${kind != null ? ' · kind: $kind' : ''}'
              ' · request $requestId',
              style: const TextStyle(fontSize: 12),
            ),
            Text(
              index == 0
                  ? 'The agent is paused waiting for your decision.'
                  : 'Queued.',
            ),
            if (optionNames.isNotEmpty)
              Text(
                'Agent options: ${optionNames.map((n) => '"$n"').join(', ')}',
              ),
            if (allowDisabled)
              const Padding(
                padding: EdgeInsets.only(top: 4),
                child: Text(
                  'No one-time approval offered. Only Reject is available.',
                ),
              ),
            if (rawInput != null) Text(rawInput),
            if (error != null)
              Padding(
                padding: const EdgeInsets.only(top: 8),
                child: Text(
                  error,
                  style: TextStyle(color: Theme.of(context).colorScheme.error),
                ),
              ),
            if (!_connected)
              const Padding(
                padding: EdgeInsets.only(top: 8),
                child: Text('Reconnecting — answers are paused.'),
              ),
            const SizedBox(height: 8),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: <Widget>[
                FilledButton(
                  onPressed: busy || allowDisabled
                      ? null
                      : () => unawaited(_answerPermission(data, 'allow_once')),
                  child: const Text('Allow once'),
                ),
                OutlinedButton(
                  onPressed: busy || allowDisabled
                      ? null
                      : () =>
                            unawaited(_answerPermission(data, 'allow_session')),
                  child: const Text('Allow for session'),
                ),
                TextButton(
                  onPressed: busy
                      ? null
                      : () => unawaited(_answerPermission(data, 'reject')),
                  style: TextButton.styleFrom(
                    foregroundColor: Theme.of(context).colorScheme.error,
                  ),
                  child: const Text('Reject'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  @override
  void dispose() {
    _unsubscribePermission();
    _unsubscribeUpdate();
    unawaited(_statusSub.cancel());
    _command.dispose();
    _args.dispose();
    _prompt.dispose();
    _sessionId.dispose();
    _modeId.dispose();
    _configId.dispose();
    _configValue.dispose();
    super.dispose();
  }

  Future<void> _loadAgents() async {
    setState(() {
      _loading = true;
      _error = null;
    });
    try {
      final agents = await widget.client.acpListAgents();
      if (!mounted) return;
      setState(() {
        _agents = agents;
        _loading = false;
      });
    } on DaemonClientException catch (error) {
      if (!mounted) return;
      setState(() {
        // The daemon's own explanation (no registry wired yet) is the answer;
        // the sanitized text is only the fallback for other failures.
        _error = error.code == 'rpc_not_implemented'
            ? error.message
            : userSafeConnectionError(error, context: 'acp.list_agents');
        _loading = false;
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(error, context: 'acp.list_agents');
          _loading = false;
        });
      }
    }
  }

  Future<void> _listSessions() async {
    final command = _command.text.trim();
    if (command.isEmpty) {
      setState(() => _sessionsError = 'Enter the agent command first.');
      return;
    }
    final args = _args.text
        .split(RegExp(r'\s+'))
        .where((arg) => arg.isNotEmpty)
        .toList(growable: false);
    setState(() {
      _sessionsLoading = true;
      _sessionsError = null;
      _status = null;
    });
    try {
      final sessions = await widget.client.acpListSessions(
        command: command,
        args: args,
      );
      if (!mounted) return;
      setState(() {
        _sessions = sessions;
        _sessionsLoading = false;
        _status = '${sessions.length} session(s) reported by $command.';
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _sessionsError = userSafeConnectionError(
            error,
            context: 'acp.list_sessions',
          );
          _sessionsLoading = false;
        });
      }
    }
  }

  Future<void> _run() async {
    final command = _command.text.trim();
    if (command.isEmpty) {
      setState(() => _runError = 'Enter the agent command first.');
      return;
    }
    final prompt = _prompt.text.trim();
    if (prompt.isEmpty) {
      setState(() => _runError = 'Enter a prompt first.');
      return;
    }
    final args = _args.text
        .split(RegExp(r'\s+'))
        .where((arg) => arg.isNotEmpty)
        .toList(growable: false);
    setState(() {
      _running = true;
      _runError = null;
      _runResult = null;
    });
    try {
      final result = await widget.client.acpRun(
        command: command,
        prompt: prompt,
        args: args,
        permissionPolicy: _permissionPolicy,
      );
      if (!mounted) return;
      setState(() {
        _running = false;
        _runResult = (result['finalText'] ?? result['stopReason'] ?? '')
            .toString();
        if (_runResult!.isEmpty) {
          _runResult = result.toString();
        }
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _runError = userSafeConnectionError(error, context: 'acp.run');
          _running = false;
        });
      }
    }
  }

  Future<void> _createSession() async {
    final command = _command.text.trim();
    if (command.isEmpty) {
      setState(() => _runError = 'Enter the agent command first.');
      return;
    }
    final args = _args.text
        .split(RegExp(r'\s+'))
        .where((arg) => arg.isNotEmpty)
        .toList(growable: false);
    setState(() {
      _creating = true;
      _createResult = null;
      _runError = null;
    });
    try {
      final result = await widget.client.acpCreateSession(
        command: command,
        args: args,
        permissionPolicy: _permissionPolicy,
      );
      if (!mounted) return;
      setState(() {
        _creating = false;
        _createResult = (result['sessionId'] ?? '').toString();
        if (_createResult!.isEmpty) {
          _createResult = result.toString();
        }
        if (_createResult!.isNotEmpty) {
          _sessionId.text = _createResult!;
        }
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _runError = userSafeConnectionError(error, context: 'acp.create_session');
          _creating = false;
        });
      }
    }
  }

  String? _requireSessionId() {
    final sessionId = _sessionId.text.trim();
    if (sessionId.isEmpty) {
      setState(() => _lifecycleError = 'Enter a session id first.');
      return null;
    }
    return sessionId;
  }

  bool _lifecycleInFlight() =>
      _lifecycleBusy.isNotEmpty || _creating || _cancelling;

  Future<Map<String, dynamic>?> _runLifecycle(
    String name,
    Future<Map<String, dynamic>> Function(String sessionId) action,
    String Function(Map<String, dynamic> result, String sessionId) describe,
  ) async {
    final sessionId = _requireSessionId();
    if (sessionId == null) return null;
    if (!_lifecycleBusy.add(name)) return null;
    setState(() {
      _lifecycleError = null;
      _lifecycleResult = null;
    });
    try {
      final result = await action(sessionId);
      if (!mounted) return null;
      setState(() => _lifecycleResult = describe(result, sessionId));
      return result;
    } on Object catch (error) {
      if (mounted) {
        setState(
          () => _lifecycleError = userSafeConnectionError(
            error,
            context: 'acp.$name',
          ),
        );
      }
      return null;
    } finally {
      if (mounted) setState(() => _lifecycleBusy.remove(name));
    }
  }

  bool _acknowledged(Map<String, dynamic> result) => result['acknowledged'] == true;

  String _ackedMessage(
    Map<String, dynamic> result,
    String sessionId,
    String verb,
    String okText,
  ) {
    if (_acknowledged(result)) return '$okText $sessionId.';
    final refusal = result['refusal'];
    final suffix = refusal is String && refusal.isNotEmpty
        ? ': $refusal'
        : '';
    return 'The agent refused to $verb session $sessionId$suffix.';
  }

  Future<void> _loadSession() async {
    await _runLifecycle(
      'load_session',
      (id) => widget.client.acpLoadSession(sessionId: id),
      (result, id) {
        final returned = (result['sessionId'] ?? id).toString();
        final count = result['updateCount'];
        final suffix = count is num ? ' (${count.toInt()} update(s) replayed)' : '';
        return 'Loaded session $returned$suffix.';
      },
    );
  }

  Future<void> _resumeSession() async {
    await _runLifecycle(
      'resume_session',
      (id) => widget.client.acpResumeSession(sessionId: id),
      (result, id) {
        final returned = (result['sessionId'] ?? id).toString();
        final count = result['updateCount'];
        final suffix = count is num ? ' (${count.toInt()} update(s) replayed)' : '';
        return 'Resumed session $returned$suffix.';
      },
    );
  }

  Future<void> _closeSession() async {
    await _runLifecycle(
      'close_session',
      (id) => widget.client.acpCloseSession(sessionId: id),
      (result, id) => _ackedMessage(result, id, 'close', 'Closed'),
    );
  }

  Future<void> _deleteSession() async {
    final sessionId = _requireSessionId();
    if (sessionId == null) return;
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (dialogContext) => AlertDialog(
        title: const Text('Delete session?'),
        content: Text(
          'Delete session $sessionId? The agent will be asked to delete it permanently.',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(dialogContext).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(dialogContext).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    await _runLifecycle(
      'delete_session',
      (id) => widget.client.acpDeleteSession(sessionId: id),
      (result, id) => _ackedMessage(result, id, 'delete', 'Deleted'),
    );
  }

  Future<void> _applyMode() async {
    final sessionId = _requireSessionId();
    if (sessionId == null) return;
    final modeId = _modeId.text.trim();
    if (modeId.isEmpty) {
      setState(() => _lifecycleError = 'Enter a mode id first.');
      return;
    }
    await _runLifecycle(
      'set_mode',
      (id) => widget.client.acpSetMode(sessionId: id, modeId: modeId),
      (result, id) =>
          'Set mode ${result['modeId'] ?? modeId} for session $id.',
    );
  }

  Future<void> _applyConfig() async {
    final sessionId = _requireSessionId();
    if (sessionId == null) return;
    final configId = _configId.text.trim();
    if (configId.isEmpty) {
      setState(() => _lifecycleError = 'Enter a config id first.');
      return;
    }
    final rawValue = _configValue.text.trim();
    final Object value;
    if (_configAsBool) {
      if (rawValue.toLowerCase() == 'true') {
        value = true;
      } else if (rawValue.toLowerCase() == 'false') {
        value = false;
      } else {
        setState(
          () => _lifecycleError =
              'Enter true or false for a boolean config value.',
        );
        return;
      }
    } else {
      if (rawValue.isEmpty) {
        setState(
          () => _lifecycleError = 'Enter a config value first.',
        );
        return;
      }
      value = rawValue;
    }
    await _runLifecycle(
      'set_config_option',
      (id) => widget.client.acpSetConfigOption(
        sessionId: id,
        configId: configId,
        value: value,
      ),
      (result, id) => 'Set config $configId for session $id.',
    );
  }

  Future<void> _promptSession() async {
    if (_promptingSession) return;
    final sessionId = _sessionId.text.trim();
    if (sessionId.isEmpty) {
      setState(() => _promptSessionError = 'Enter a session id first.');
      return;
    }
    final prompt = _prompt.text.trim();
    if (prompt.isEmpty) {
      setState(() => _promptSessionError = 'Enter a prompt first.');
      return;
    }
    setState(() {
      _promptingSession = true;
      _promptSessionError = null;
      _promptSessionResult = null;
    });
    try {
      final result = await widget.client.acpPrompt(
        sessionId: sessionId,
        prompt: prompt,
        permissionPolicy: _permissionPolicy,
      );
      if (!mounted) return;
      setState(() {
        _promptingSession = false;
        _promptSessionResult =
            (result['finalText'] ?? result['stopReason'] ?? '').toString();
        if (_promptSessionResult!.isEmpty) {
          _promptSessionResult = result.toString();
        }
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _promptSessionError = userSafeConnectionError(
            error,
            context: 'acp.prompt',
          );
          _promptingSession = false;
        });
      }
    }
  }

  Future<void> _cancel() async {
    final sessionId = _sessionId.text.trim();
    if (sessionId.isEmpty) {
      setState(() => _cancelResult = 'Enter a session id first.');
      return;
    }
    final command = _command.text.trim();
    setState(() {
      _cancelling = true;
      _cancelResult = null;
    });
    try {
      final ok = await widget.client.acpCancel(
        sessionId: sessionId,
        command: command.isEmpty ? null : command,
      );
      if (!mounted) return;
      setState(() {
        _cancelling = false;
        _cancelResult = ok ? 'Cancelled $sessionId.' : 'Cancel not acknowledged.';
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _cancelResult = userSafeConnectionError(error, context: 'acp.cancel');
          _cancelling = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      appBar: AppBar(title: const Text('ACP Agents')),
      floatingActionButton: FloatingActionButton.extended(
        onPressed: _loading ? null : _loadAgents,
        icon: const Icon(Icons.refresh),
        label: const Text('Reload'),
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          if (_pendingPermissions.isNotEmpty) ...<Widget>[
            Text(
              'Pending permissions (${_pendingPermissions.length})',
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            const SizedBox(height: 4),
            for (var i = 0; i < _pendingPermissions.length; i++)
              _pendingPermissionCard(_pendingPermissions[i], i),
            const Divider(),
          ],
          if (_recentUpdates.isNotEmpty) ...<Widget>[
            Text(
              'Updates (${_recentUpdates.length})',
              style: const TextStyle(fontWeight: FontWeight.bold),
            ),
            const SizedBox(height: 4),
            for (var i = 0; i < _recentUpdates.length; i++)
              _updateTile(_recentUpdates[i], i),
            const Divider(),
          ],
          const Text(
            'Registered agents',
            style: TextStyle(fontWeight: FontWeight.bold),
          ),
          const SizedBox(height: 8),
          if (_loading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else if (_error != null)
            _AcpNotice(_error!)
          else if (_agents.isEmpty)
            const _AcpNotice('No ACP agent is registered on the daemon.')
          else
            for (final agent in _agents)
              ListTile(
                leading: const Icon(Icons.smart_toy_outlined),
                title: Text((agent['name'] ?? agent['id'] ?? '').toString()),
                subtitle: Text((agent['description'] ?? '').toString()),
              ),
          if (_status != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_status!),
            ),
          const Divider(),
          const Text(
            'Sessions of an agent command',
            style: TextStyle(fontWeight: FontWeight.bold),
          ),
          const SizedBox(height: 4),
          const Text(
            'The daemon spawns this command to ask it for its sessions; '
            'nothing is stored client-side.',
            style: TextStyle(fontSize: 12),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _command,
            decoration: const InputDecoration(
              labelText: 'Agent command',
              hintText: 'npx @zed-industries/claude-code-acp',
            ),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _args,
            decoration: const InputDecoration(
              labelText: 'Arguments (space separated)',
            ),
          ),
          const SizedBox(height: 8),
          SegmentedButton<String>(
            segments: const <ButtonSegment<String>>[
              ButtonSegment<String>(value: 'auto-all', label: Text('Auto-all')),
              ButtonSegment<String>(
                value: 'auto-read',
                label: Text('Auto-read'),
              ),
              ButtonSegment<String>(value: 'prompt', label: Text('Ask me')),
            ],
            selected: <String>{_permissionPolicy},
            onSelectionChanged: (selection) {
              setState(() => _permissionPolicy = selection.first);
            },
          ),
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _sessionsLoading ? null : _listSessions,
              child: const Text('List sessions'),
            ),
          ),
          if (_sessionsError != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _sessionsError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_sessionsLoading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else
            for (final session in _sessions)
              ListTile(
                leading: const Icon(Icons.folder_outlined),
                title: Text(
                  (session['title'] ?? session['sessionId'] ?? '').toString(),
                ),
                subtitle: Text((session['cwd'] ?? '').toString()),
              ),
          const Divider(),
          const Text(
            'Run / prompt an agent',
            style: TextStyle(fontWeight: FontWeight.bold),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _prompt,
            minLines: 2,
            maxLines: 4,
            decoration: const InputDecoration(
              labelText: 'Prompt',
            ),
          ),
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _running ? null : _run,
              child: const Text('Run'),
            ),
          ),
          if (_runError != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _runError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_running)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else if (_runResult != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_runResult!),
            ),
          if (_promptSessionError != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _promptSessionError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_promptingSession)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else if (_promptSessionResult != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_promptSessionResult!),
            ),
          const Divider(),
          const Text(
            'Session management',
            style: TextStyle(fontWeight: FontWeight.bold),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _sessionId,
            decoration: const InputDecoration(
              labelText: 'Session id',
            ),
          ),
          const SizedBox(height: 8),
          Wrap(
            alignment: WrapAlignment.end,
            spacing: 8,
            runSpacing: 8,
            children: <Widget>[
              FilledButton(
                onPressed:
                    _promptingSession || _lifecycleInFlight() || !_connected
                    ? null
                    : _promptSession,
                child: const Text('Prompt session'),
              ),
              FilledButton(
                onPressed: _creating || _lifecycleBusy.isNotEmpty
                    ? null
                    : _createSession,
                child: const Text('Create session'),
              ),
              FilledButton(
                onPressed: _cancelling || _lifecycleInFlight() || !_connected
                    ? null
                    : _cancel,
                child: const Text('Cancel'),
              ),
              FilledButton(
                onPressed: _lifecycleInFlight() || !_connected
                    ? null
                    : _loadSession,
                child: const Text('Load session'),
              ),
              FilledButton(
                onPressed: _lifecycleInFlight() || !_connected
                    ? null
                    : _resumeSession,
                child: const Text('Resume session'),
              ),
              FilledButton(
                onPressed: _lifecycleInFlight() || !_connected
                    ? null
                    : _closeSession,
                child: const Text('Close session'),
              ),
              FilledButton(
                onPressed: _lifecycleInFlight() || !_connected
                    ? null
                    : _deleteSession,
                child: const Text('Delete session'),
              ),
            ],
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _modeId,
            decoration: const InputDecoration(
              labelText: 'Mode id',
            ),
          ),
          const SizedBox(height: 8),
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _lifecycleInFlight() || !_connected
                  ? null
                  : _applyMode,
              child: const Text('Apply mode'),
            ),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _configId,
            decoration: const InputDecoration(
              labelText: 'Config id',
            ),
          ),
          const SizedBox(height: 8),
          TextField(
            controller: _configValue,
            decoration: InputDecoration(
              labelText: _configAsBool
                  ? 'Config value (true or false)'
                  : 'Config value',
            ),
          ),
          SwitchListTile(
            contentPadding: EdgeInsets.zero,
            title: const Text('Boolean value'),
            value: _configAsBool,
            onChanged: (value) => setState(() => _configAsBool = value),
          ),
          Align(
            alignment: Alignment.centerRight,
            child: FilledButton(
              onPressed: _lifecycleInFlight() || !_connected
                  ? null
                  : _applyConfig,
              child: const Text('Apply config'),
            ),
          ),
          if (_creating || _cancelling || _lifecycleBusy.isNotEmpty)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            ),
          if (_createResult != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_createResult!),
            ),
          if (_cancelResult != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_cancelResult!),
            ),
          if (_lifecycleError != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _lifecycleError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_lifecycleResult != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(_lifecycleResult!),
            ),
        ],
      ),
    );
  }
}

class _AcpNotice extends StatelessWidget {
  const _AcpNotice(this.message);

  final String message;

  @override
  Widget build(BuildContext context) {
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: Text(
        message,
        style: TextStyle(color: Theme.of(context).colorScheme.outline),
      ),
    );
  }
}
