// SPDX-License-Identifier: GPL-3.0-or-later

// ACP (Agent Client Protocol) status surface. The daemon has no persistent
// agent registry yet, so `acp.list_agents` answers `rpc_not_implemented` and
// that message is shown verbatim instead of an invented agent list.
// `acp.list_sessions` spawns the agent process the user names, so it is only
// run on request.

import 'dart:async';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:flutter/material.dart';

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
  bool _creating = false;
  bool _cancelling = false;
  String? _createResult;
  String? _cancelResult;

  @override
  void initState() {
    super.initState();
    unawaited(_loadAgents());
  }

  @override
  void dispose() {
    _command.dispose();
    _args.dispose();
    _prompt.dispose();
    _sessionId.dispose();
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
      );
      if (!mounted) return;
      setState(() {
        _running = false;
        _runResult = (result['finalText'] ?? result['stopReason'] ?? '').toString();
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
          const Divider(),
          const Text(
            'Create / cancel a session',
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
          Row(
            mainAxisAlignment: MainAxisAlignment.end,
            children: <Widget>[
              FilledButton(
                onPressed: _creating ? null : _createSession,
                child: const Text('Create session'),
              ),
              const SizedBox(width: 8),
              FilledButton(
                onPressed: _cancelling ? null : _cancel,
                child: const Text('Cancel'),
              ),
            ],
          ),
          if (_creating || _cancelling)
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
