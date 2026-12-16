// SPDX-License-Identifier: MIT

// MCP integration surface. Every row comes from a daemon verb: the configured
// servers and their masked config from `mcp.config.get` / `mcp.status`, the
// registry from `mcp.list_servers`, and a server's tools from
// `mcp.tools_list`. Nothing here keeps client-only state: the daemon owns the
// config, and the masked view it returns is rendered as-is so a credential
// never reaches the widget tree.

import 'dart:async';
import 'dart:convert';

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';

import '../../connection/connection_error.dart';
import '../../daemon_client/daemon_client.dart';

/// One configured server from `mcp.config.get`.
class _ServerConfig {
  const _ServerConfig({required this.name, required this.config});

  final String name;
  final Map<String, dynamic> config;

  String get transport => config['transport']?.toString() ?? 'stdio';

  /// The command (stdio) or URL (http) the server is reached through.
  String get target {
    final command = config['command']?.toString() ?? '';
    if (command.isNotEmpty) return command;
    final url = config['url']?.toString() ?? '';
    if (url.isNotEmpty) return url;
    return 'not configured';
  }
}

/// One registry entry from `mcp.list_servers`.
class _RegistryServer {
  const _RegistryServer({
    required this.name,
    required this.description,
    required this.url,
  });

  factory _RegistryServer.fromJson(Map<String, dynamic> json) =>
      _RegistryServer(
        name: (json['name'] ?? '').toString(),
        description: (json['description'] ?? '').toString(),
        url: (json['url'] ?? '').toString(),
      );

  final String name;
  final String description;
  final String url;
}

class McpConfigScreen extends StatefulWidget {
  const McpConfigScreen({super.key, required this.client});

  final DaemonClient client;

  @override
  State<McpConfigScreen> createState() => _McpConfigScreenState();
}

class _McpConfigScreenState extends State<McpConfigScreen> {
  Map<String, dynamic> _config = const <String, dynamic>{};
  List<String> _enabled = const <String>[];
  List<_RegistryServer> _registry = const <_RegistryServer>[];
  bool _loading = true;
  bool _registryLoading = false;
  String? _error;
  String? _registryError;

  /// Invalidates reads started before a newer state change so a slower earlier
  /// read cannot overwrite the newer view.
  int _loadGen = 0;

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final gen = ++_loadGen;
    setState(() {
      _loading = true;
      _error = null;
    });
    // Independent reads: one failing verb must not erase the other's result,
    // so each is lifted to a `Future<Object?>` that carries either the value
    // or the sanitized message.
    final results = await Future.wait(<Future<Object?>>[
      widget.client.mcpConfigGet().then<Object?>(
        (value) => value,
        onError: (Object error) {
          return userSafeConnectionError(error, context: 'mcp.config.get');
        },
      ),
      widget.client.mcpStatus().then<Object?>(
        (value) => value,
        onError: (Object error) {
          return userSafeConnectionError(error, context: 'mcp.status');
        },
      ),
    ]);
    if (!mounted || gen != _loadGen) return;
    final config = results[0];
    final enabled = results[1];
    setState(() {
      if (config is Map<String, dynamic>) {
        _config = config;
      } else if (config is String) {
        _error = config;
      }
      if (enabled is List<String>) {
        _enabled = enabled;
      } else if (enabled is String) {
        _error ??= enabled;
      }
      _loading = false;
    });
  }

  Future<void> _loadRegistry() async {
    setState(() {
      _registryLoading = true;
      _registryError = null;
    });
    try {
      final servers = await widget.client.mcpListServers();
      if (!mounted) return;
      setState(() {
        _registry = servers
            .map(_RegistryServer.fromJson)
            .toList(growable: false);
        _registryLoading = false;
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _registryError = userSafeConnectionError(
            error,
            context: 'mcp.list_servers',
          );
          _registryLoading = false;
        });
      }
    }
  }

  List<_ServerConfig> get _servers {
    final names = _config.keys.toList()..sort();
    return <_ServerConfig>[
      for (final name in names)
        if (_config[name] != null)
          _ServerConfig(
            name: name,
            config: _config[name] is Map<String, dynamic>
                ? _config[name] as Map<String, dynamic>
                : const <String, dynamic>{},
          ),
    ];
  }

  @override
  Widget build(BuildContext context) {
    final servers = _servers;
    return Scaffold(
      appBar: AppBar(title: const Text('MCP Servers')),
      floatingActionButton: FloatingActionButton.extended(
        onPressed: _loading ? null : _load,
        icon: const Icon(Icons.refresh),
        label: const Text('Reload'),
      ),
      body: ListView(
        padding: const EdgeInsets.all(16),
        children: <Widget>[
          Row(
            children: <Widget>[
              const Expanded(
                child: Text(
                  'Configured by the daemon',
                  style: TextStyle(fontWeight: FontWeight.bold),
                ),
              ),
              TextButton.icon(
                key: const Key('mcp-add-server'),
                onPressed: _loading ? null : _addServer,
                icon: const Icon(Icons.add),
                label: const Text('Add server'),
              ),
            ],
          ),
          const SizedBox(height: 8),
          if (_loading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else if (servers.isEmpty)
            const _McpNotice('No MCP server is configured on the daemon.')
          else
            for (final server in servers) _buildServerCard(server),
          if (_error != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _error!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          const Divider(),
          Row(
            children: <Widget>[
              const Expanded(
                child: Text(
                  'Registry',
                  style: TextStyle(fontWeight: FontWeight.bold),
                ),
              ),
              TextButton.icon(
                onPressed: _registryLoading ? null : _loadRegistry,
                icon: const Icon(Icons.travel_explore_outlined),
                label: const Text('Search'),
              ),
            ],
          ),
          if (_registryLoading)
            const Padding(
              padding: EdgeInsets.symmetric(vertical: 16),
              child: Center(child: CircularProgressIndicator()),
            )
          else
            for (final server in _registry)
              ListTile(
                leading: const Icon(Icons.extension_outlined),
                title: Text(server.name),
                subtitle: Text(
                  server.description.isEmpty
                      ? server.url
                      : '${server.description}\n${server.url}',
                ),
              ),
          if (_registryError != null)
            Padding(
              padding: const EdgeInsets.only(top: 8),
              child: Text(
                _registryError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
        ],
      ),
    );
  }

  Widget _buildServerCard(_ServerConfig server) {
    final enabled = _enabled.contains(server.name);
    return Card(
      margin: const EdgeInsets.only(bottom: 8),
      child: Padding(
        padding: const EdgeInsets.all(12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: <Widget>[
            Row(
              children: <Widget>[
                Expanded(
                  child: Text(
                    server.name,
                    style: const TextStyle(fontWeight: FontWeight.bold),
                  ),
                ),
                Chip(
                  avatar: Icon(
                    enabled
                        ? Icons.check_circle_outline
                        : Icons.pause_circle_outline,
                    size: 16,
                  ),
                  label: Text(enabled ? 'enabled' : 'disabled'),
                ),
              ],
            ),
            const SizedBox(height: 4),
            Text('${server.transport} · ${server.target}'),
            const SizedBox(height: 8),
            const Text(
              'Config (secrets masked)',
              style: TextStyle(fontWeight: FontWeight.w600),
            ),
            const SizedBox(height: 4),
            for (final entry in server.config.entries)
              Padding(
                padding: const EdgeInsets.only(bottom: 2),
                child: Text('${entry.key}: ${_renderValue(entry.value)}'),
              ),
            const SizedBox(height: 8),
            Row(
              mainAxisAlignment: MainAxisAlignment.end,
              children: <Widget>[
                TextButton.icon(
                  key: Key('mcp-delete-${server.name}'),
                  onPressed: _loading ? null : () => _deleteServer(server),
                  icon: const Icon(Icons.delete_outline),
                  label: const Text('Delete'),
                ),
                const SizedBox(width: 8),
                FilledButton.tonalIcon(
                  onPressed: _loading
                      ? null
                      : () => _editServer(server),
                  icon: const Icon(Icons.edit_outlined),
                  label: const Text('Edit'),
                ),
                const SizedBox(width: 8),
                FilledButton.tonalIcon(
                  onPressed: _registryLoading ? null : () => _showTools(server),
                  icon: const Icon(Icons.list_alt_outlined),
                  label: const Text('Tools'),
                ),
              ],
            ),
          ],
        ),
      ),
    );
  }

  /// Config values are rendered compactly: containers as JSON, everything else
  /// as its string form. The daemon already masked credentials, so no value is
  /// filtered here.
  static String _renderValue(Object? value) {
    if (value is String) return value.isEmpty ? '(empty)' : value;
    if (value == null) return 'null';
    return value.toString();
  }

  Future<void> _showTools(_ServerConfig server) async {
    await showDialog<void>(
      context: context,
      builder: (context) =>
          _McpToolsDialog(client: widget.client, server: server),
    );
  }

  Future<void> _editServer(_ServerConfig server) async {
    final saved = await showDialog<bool>(
      context: context,
      builder: (context) => _McpEditDialog(client: widget.client, server: server),
    );
    if (saved == true && mounted) {
      await _load();
    }
  }

  Future<void> _addServer() async {
    final added = await showDialog<bool>(
      context: context,
      builder: (context) => _McpAddDialog(
        client: widget.client,
        existingNames: _servers.map((s) => s.name).toSet(),
      ),
    );
    if (added == true && mounted) {
      await _load();
    }
  }

  Future<void> _deleteServer(_ServerConfig server) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (context) => AlertDialog(
        title: Text('Delete ${server.name}?'),
        content: Text(
          'Remove "${server.name}" from the daemon MCP configuration?',
        ),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true || !mounted) return;
    setState(() => _error = null);
    try {
      final ok = await widget.client.mcpConfigSet(<String, dynamic>{
        server.name: null,
      });
      if (!mounted) return;
      if (ok) {
        await _load();
      } else {
        setState(() => _error = 'Delete failed.');
      }
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(error, context: 'mcp.config.set');
        });
      }
    }
  }
}

class _McpNotice extends StatelessWidget {
  const _McpNotice(this.message);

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

/// Lists one server's tools through `mcp.tools_list`. The transport target
/// comes from the masked config the daemon returned, so a stdio server is
/// spawned with its stored command and args.
class _McpToolsDialog extends StatefulWidget {
  const _McpToolsDialog({required this.client, required this.server});

  final DaemonClient client;
  final _ServerConfig server;

  @override
  State<_McpToolsDialog> createState() => _McpToolsDialogState();
}

class _McpToolsDialogState extends State<_McpToolsDialog> {
  List<Map<String, dynamic>> _tools = const <Map<String, dynamic>>[];
  bool _loading = true;
  String? _error;
  String? _testStatus;

  /// Transport args/env forwarded to `mcp.test` / `mcp.tools_call` (token is
  /// never read from or echoed back to the UI).
  List<String> get _args {
    final args = widget.server.config['args'];
    return args is List
        ? args.whereType<String>().toList(growable: false)
        : const <String>[];
  }

  Map<String, String>? get _env {
    final env = widget.server.config['env'];
    return env is Map<String, dynamic>
        ? env.map(
            (key, value) =>
                MapEntry<String, String>(key, value?.toString() ?? ''),
          )
        : null;
  }

  @override
  void initState() {
    super.initState();
    unawaited(_load());
  }

  Future<void> _load() async {
    final config = widget.server.config;
    try {
      final tools = await widget.client.mcpToolsList(
        command: config['command']?.toString(),
        args: _args,
        env: _env,
        url: config['url']?.toString(),
        transport: config['transport']?.toString(),
      );
      if (!mounted) return;
      setState(() {
        _tools = tools;
        _loading = false;
      });
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(error, context: 'mcp.tools_list');
          _loading = false;
        });
      }
    }
  }

  Future<void> _test() async {
    final config = widget.server.config;
    setState(() => _testStatus = 'Testing…');
    try {
      final count = await widget.client.mcpTest(
        command: config['command']?.toString(),
        args: _args,
        env: _env,
        url: config['url']?.toString(),
        transport: config['transport']?.toString(),
      );
      if (!mounted) return;
      setState(() => _testStatus = 'OK · $count tool(s)');
    } on Object catch (error) {
      if (mounted) {
        setState(
          () => _testStatus = userSafeConnectionError(
            error,
            context: 'mcp.test',
          ),
        );
      }
    }
  }

  Future<void> _callTool(Map<String, dynamic> tool) async {
    final name = (tool['name'] ?? '').toString();
    if (name.isEmpty) return;
    final rawArgs = await showDialog<String>(
      context: context,
      builder: (context) => _ToolCallArgsDialog(toolName: name),
    );
    if (rawArgs == null || !mounted) return;
    final raw = rawArgs.trim();

    Map<String, dynamic> parsed;
    try {
      final value = raw.isEmpty ? <String, dynamic>{} : jsonDecode(raw);
      if (value is! Map<String, dynamic>) {
        throw const FormatException('arguments must be a JSON object');
      }
      parsed = value;
    } on FormatException catch (e) {
      if (mounted) setState(() => _testStatus = e.message);
      return;
    }

    final config = widget.server.config;
    setState(() => _testStatus = 'Calling $name…');
    try {
      final result = await widget.client.mcpToolsCall(
        tool: name,
        arguments: parsed,
        command: config['command']?.toString(),
        args: _args,
        env: _env,
        url: config['url']?.toString(),
        transport: config['transport']?.toString(),
      );
      if (!mounted) return;
      final preview = result.text.isNotEmpty
          ? result.text
          : '${result.content.length} content item(s)';
      setState(
        () => _testStatus = result.isError
            ? 'Error: $preview'
            : 'Result: $preview',
      );
    } on Object catch (error) {
      if (mounted) {
        setState(
          () => _testStatus = userSafeConnectionError(
            error,
            context: 'mcp.tools_call',
          ),
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text('${widget.server.name} tools'),
      content: SizedBox(
        width: double.maxFinite,
        child: _loading
            ? const Padding(
                padding: EdgeInsets.symmetric(vertical: 24),
                child: Center(child: CircularProgressIndicator()),
              )
            : _error != null
            ? Text(_error!)
            : _tools.isEmpty
            ? const Text('This server exposes no tools.')
            : ListView(
                shrinkWrap: true,
                children: <Widget>[
                  if (_testStatus != null)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: Text(_testStatus!),
                    ),
                  for (final tool in _tools)
                    ListTile(
                      dense: true,
                      leading: const Icon(Icons.bolt_outlined),
                      title: Text((tool['name'] ?? '').toString()),
                      subtitle: Text((tool['description'] ?? '').toString()),
                      trailing: IconButton(
                        icon: const Icon(Icons.play_arrow),
                        tooltip: 'Call tool',
                        onPressed: () => _callTool(tool),
                      ),
                    ),
                ],
              ),
      ),
      actions: <Widget>[
        OutlinedButton.icon(
          onPressed: _test,
          icon: const Icon(Icons.wifi_tethering),
          label: const Text('Test'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Close'),
        ),
      ],
    );
  }
}


/// Collects JSON object arguments for one MCP tool call, owning the
/// [TextEditingController] lifecycle until the dialog route finishes exiting.
class _ToolCallArgsDialog extends StatefulWidget {
  const _ToolCallArgsDialog({required this.toolName});

  final String toolName;

  @override
  State<_ToolCallArgsDialog> createState() => _ToolCallArgsDialogState();
}

class _ToolCallArgsDialogState extends State<_ToolCallArgsDialog> {
  late final TextEditingController _args;

  @override
  void initState() {
    super.initState();
    _args = TextEditingController();
  }

  @override
  void dispose() {
    _args.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    return AlertDialog(
      title: Text('Call ${widget.toolName}'),
      content: TextField(
        controller: _args,
        decoration: const InputDecoration(
          labelText: 'Arguments (JSON object)',
          hintText: '{}',
        ),
        maxLines: 3,
      ),
      actions: <Widget>[
        TextButton(
          onPressed: () => Navigator.of(context).pop(),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: () => Navigator.of(context).pop(_args.text),
          child: const Text('Call'),
        ),
      ],
    );
  }
}

/// Edits one MCP server's masked config and writes it back through
/// `mcp.config.set`. Secret fields are write-only: they start blank and are
/// only included in the patch when the user types a non-empty value, so a
/// blank field can never wipe or rotate a stored credential.
class _McpEditDialog extends StatefulWidget {
  const _McpEditDialog({required this.client, required this.server});

  final DaemonClient client;
  final _ServerConfig server;

  @override
  State<_McpEditDialog> createState() => _McpEditDialogState();
}

class _McpEditDialogState extends State<_McpEditDialog> {
  late final Map<String, TextEditingController> _controllers;
  late final Map<String, String> _initial;
  bool _saving = false;
  String? _status;
  String? _error;

  @override
  void initState() {
    super.initState();
    _controllers = <String, TextEditingController>{};
    _initial = <String, String>{};
    for (final entry in widget.server.config.entries) {
      final key = entry.key;
      if (key == 'token') {
        _controllers[key] = TextEditingController();
        _initial[key] = '';
        continue;
      }
      final text = entry.value is String
          ? entry.value as String
          : (entry.value == null ? '' : jsonEncode(entry.value));
      _controllers[key] = TextEditingController(text: text);
      _initial[key] = text;
    }
  }

  @override
  void dispose() {
    for (final c in _controllers.values) {
      c.dispose();
    }
    super.dispose();
  }

  Future<void> _save() async {
    setState(() {
      _saving = true;
      _status = null;
      _error = null;
    });
    final patch = <String, dynamic>{};
    for (final entry in _controllers.entries) {
      final key = entry.key;
      final text = entry.value.text;
      if (key == 'token') {
        if (text.trim().isNotEmpty) {
          patch[key] = text.trim();
        }
        continue;
      }
      if (text == _initial[key]) continue;
      Object value = text;
      try {
        value = jsonDecode(text);
      } on FormatException {
        value = text;
      }
      patch[key] = value;
    }
    try {
      final ok = await widget.client.mcpConfigSet(
        <String, dynamic>{widget.server.name: patch},
      );
      if (!mounted) return;
      if (ok) {
        setState(() {
          _status = 'Saved';
          _saving = false;
        });
        Navigator.of(context).pop(true);
      } else {
        setState(() {
          _error = 'Save failed.';
          _saving = false;
        });
      }
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(error, context: 'mcp.config.set');
          _saving = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final keys = _controllers.keys.toList()..sort();
    final dialog = AlertDialog(
      title: Text('Edit ${widget.server.name}'),
      content: SizedBox(
        width: double.maxFinite,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: <Widget>[
              for (final key in keys)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: TextField(
                    controller: _controllers[key],
                    obscureText: key == 'token',
                    decoration: InputDecoration(
                      labelText: key,
                      hintText: key == 'token'
                          ? 'write-only (leave blank to keep)'
                          : null,
                    ),
                    maxLines: key == 'token' ? 1 : 3,
                  ),
                ),
              if (_status != null)
                Text(
                  _status!,
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.primary,
                  ),
                ),
              if (_error != null)
                Text(
                  _error!,
                  style: TextStyle(
                    color: Theme.of(context).colorScheme.error,
                  ),
                ),
            ],
          ),
        ),
      ),
      actions: <Widget>[
        TextButton(
          onPressed: _saving ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _saving ? null : _save,
          child: _saving
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Text('Save'),
        ),
      ],
    );
    return PopScope<bool>(canPop: !_saving, child: dialog);
  }
}

/// Adds one new MCP server to the daemon-owned config via `mcp.config.set`.
class _McpAddDialog extends StatefulWidget {
  const _McpAddDialog({
    required this.client,
    required this.existingNames,
  });

  final DaemonClient client;
  final Set<String> existingNames;

  @override
  State<_McpAddDialog> createState() => _McpAddDialogState();
}

class _McpAddDialogState extends State<_McpAddDialog> {
  late final TextEditingController _name;
  late final TextEditingController _target;
  String _transport = 'stdio';
  bool _saving = false;
  String? _error;

  @override
  void initState() {
    super.initState();
    _name = TextEditingController();
    _target = TextEditingController();
  }

  @override
  void dispose() {
    _name.dispose();
    _target.dispose();
    super.dispose();
  }

  Future<void> _save() async {
    final name = _name.text.trim();
    final target = _target.text.trim();
    if (name.isEmpty) {
      setState(() => _error = 'Server name is required.');
      return;
    }
    if (widget.existingNames.contains(name)) {
      setState(() => _error = 'A server named "$name" already exists.');
      return;
    }
    if (target.isEmpty) {
      setState(
        () => _error =
            _transport == 'stdio' ? 'Command is required.' : 'URL is required.',
      );
      return;
    }
    setState(() {
      _saving = true;
      _error = null;
    });
    final payload = <String, dynamic>{
      name: <String, dynamic>{
        'transport': _transport,
        if (_transport == 'stdio') 'command': target else 'url': target,
        'enabled': true,
      },
    };
    try {
      final ok = await widget.client.mcpConfigSet(payload);
      if (!mounted) return;
      if (ok) {
        Navigator.of(context).pop(true);
      } else {
        setState(() {
          _error = 'Save failed.';
          _saving = false;
        });
      }
    } on Object catch (error) {
      if (mounted) {
        setState(() {
          _error = userSafeConnectionError(error, context: 'mcp.config.set');
          _saving = false;
        });
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final isStdio = _transport == 'stdio';
    final dialog = AlertDialog(
      title: const Text('Add MCP server'),
      content: SizedBox(
        width: double.maxFinite,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            crossAxisAlignment: CrossAxisAlignment.start,
            children: <Widget>[
              TextField(
                key: const Key('mcp-add-name'),
                controller: _name,
                decoration: const InputDecoration(
                  labelText: 'Server name',
                  hintText: 'filesystem',
                ),
              ),
              const SizedBox(height: 12),
              Wrap(
                spacing: 8,
                children: <Widget>[
                  ChoiceChip(
                    key: const Key('mcp-add-transport-stdio'),
                    label: const Text('stdio'),
                    selected: isStdio,
                    onSelected: _saving
                        ? null
                        : (_) => setState(() => _transport = 'stdio'),
                  ),
                  ChoiceChip(
                    key: const Key('mcp-add-transport-http'),
                    label: const Text('http'),
                    selected: !isStdio,
                    onSelected: _saving
                        ? null
                        : (_) => setState(() => _transport = 'http'),
                  ),
                ],
              ),
              const SizedBox(height: 12),
              TextField(
                key: const Key('mcp-add-target'),
                controller: _target,
                decoration: InputDecoration(
                  labelText: isStdio ? 'Command' : 'URL',
                  hintText: isStdio ? 'npx' : 'https://example.invalid/mcp',
                ),
              ),
              if (_error != null)
                Padding(
                  padding: const EdgeInsets.only(top: 8),
                  child: Text(
                    _error!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
            ],
          ),
        ),
      ),
      actions: <Widget>[
        TextButton(
          onPressed: _saving ? null : () => Navigator.of(context).pop(false),
          child: const Text('Cancel'),
        ),
        FilledButton(
          onPressed: _saving ? null : _save,
          child: _saving
              ? const SizedBox(
                  width: 16,
                  height: 16,
                  child: CircularProgressIndicator(strokeWidth: 2),
                )
              : const Text('Add'),
        ),
      ],
    );
    return PopScope<bool>(canPop: !_saving, child: dialog);
  }
}
