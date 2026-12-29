// SPDX-License-Identifier: MIT

// Widget tests for the providers form: save/delete must go through the
// daemon RPCs, validate required fields before any call, render only daemon
// provider metadata, and show RPC errors instead of optimistic success.
// Secrets are never part of a list reply, so the tiles below assert that only
// metadata is rendered and no key is ever sent back on list/delete.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_screen.dart';

import 'support/fakes.dart';

class _RecordingProviderClient extends FakeChatClient {
  final List<({String action, Map<String, dynamic>? payload})> calls =
      <({String action, Map<String, dynamic>? payload})>[];
  RpcReply Function(String action, Map<String, dynamic>? payload) handler = (
    action,
    payload,
  ) => RpcReply(action: action, ok: true, data: <String, dynamic>{});

  @override
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    calls.add((action: action, payload: payload));
    return handler(action, payload);
  }
}

RpcReply _ok(String action, Object? data) =>
    RpcReply(action: action, ok: true, data: data);
RpcReply _err(String action, String message) => RpcReply(
  action: action,
  ok: false,
  error: RpcError(code: 'rpc_bad_payload', message: message),
);

/// A mixed registry can come from an older daemon. Only current chat
/// adapters may populate the account editor, even when a retired family
/// presents itself as compatible.
List<Map<String, dynamic>> _registryProviders() => <Map<String, dynamic>>[
  <String, dynamic>{
    'id': 'openai',
    'label': 'OpenAI',
    'category': 'chat',
    'kind': 'open-ai-compatible',
    'baseUrl': 'https://api.openai.com/v1',
    'compat': <String, dynamic>{'chat': true},
    'credentials': <Map<String, dynamic>>[
      <String, dynamic>{
        'key': 'api_key',
        'label': 'API Key',
        'secret': true,
        'required': true,
      },
    ],
  },
  <String, dynamic>{
    'id': 'ollama',
    'label': 'Local server',
    'category': 'chat',
    'kind': 'local-server',
    'baseUrl': 'http://localhost:11434/v1',
  },
  <String, dynamic>{
    'id': 'google-generative-ai',
    'label': 'Retired family',
    'category': 'chat',
    'kind': 'open-ai-compatible',
  },
  <String, dynamic>{
    'id': 'other',
    'label': 'Retired adapter',
    'category': 'chat',
    'kind': 'anthropic',
  },
  <String, dynamic>{
    'id': 'openai-audio-speech',
    'label': 'Speech only',
    'category': 'speech',
    'kind': 'open-ai-compatible',
  },
  <String, dynamic>{
    'id': 'whisper-local',
    'label': 'Whisper',
    'category': 'transcription',
  },
];

Map<String, dynamic> _seededProvider() => <String, dynamic>{
  'id': 'p-openai',
  'kind': 'open-ai-compatible',
  'model': 'gpt',
  'baseUrl': 'https://api.openai.com/v1',
  'enabled': true,
};

Future<_RecordingProviderClient> _pump(
  tester, {
  List<Map<String, dynamic>> providers = const <Map<String, dynamic>>[],
  String? initialProviderId,
}) async {
  final client = _RecordingProviderClient()..emitStatus(DaemonConnectionState.connected);
  addTearDown(client.dispose);
  client.handler = (action, _) {
    if (action == 'providers.list') {
      return _ok(action, <String, dynamic>{'providers': providers});
    }
    if (action == 'providers.delete') {
      return _ok(action, <String, dynamic>{'ok': true, 'deleted': true});
    }
    if (action == 'providers.models') {
      return _ok(action, <String, dynamic>{
        'providerId': 'p1',
        'models': <Map<String, dynamic>>[],
      });
    }
    if (action == 'providers.registry') {
      return _ok(action, <String, dynamic>{
        'version': 1,
        'providers': _registryProviders(),
      });
    }
    return _ok(action, <String, dynamic>{'ok': true, 'id': 'p1'});
  };
  await tester.pumpWidget(
    MaterialApp(
      home: Scaffold(
        body: ProvidersScreen(client: client, initialProviderId: initialProviderId),
      ),
    ),
  );
  await tester.pumpAndSettle();
  return client;
}

/// Drive the add flow the way a user does: open the definitions picker
/// (which fetches `providers.registry` on tap) and choose [label].
Future<void> selectKind(WidgetTester tester, String definitionLabel) async {
  final browse = find.widgetWithText(OutlinedButton, 'Browse definitions');
  await reveal(tester, browse, dragOffset: const Offset(0, 400));
  await tester.ensureVisible(browse);
  await tester.pumpAndSettle();
  await tester.tap(browse);
  await tester.pumpAndSettle();
  final picker = find.widgetWithText(
    DropdownButtonFormField<String>,
    'Definition',
  );
  await reveal(tester, picker, dragOffset: const Offset(0, 400));
  await tester.ensureVisible(picker);
  await tester.pumpAndSettle();
  await tester.tap(picker);
  await tester.pumpAndSettle();
  await tester.tap(find.text(definitionLabel).last);
  await tester.pumpAndSettle();
}

/// The screen renders one ListView: rows below the fold are only built once
/// scrolled into view, so scroll until the target exists (as a user would).
Future<void> reveal(
  WidgetTester tester,
  Finder finder, {
  Offset dragOffset = const Offset(0, -400),
}) async {
  final scroll = find.byType(Scrollable).first;
  for (var i = 0; i < 40 && finder.evaluate().isEmpty; i++) {
    await tester.drag(scroll, dragOffset);
    await tester.pumpAndSettle();
  }
}

/// Status and error banners live at the top of the ListView; after the form
/// has been scrolled they are built but off-stage, so scroll back to them.
Future<void> revealStatus(WidgetTester tester, Finder finder) =>
    reveal(tester, finder, dragOffset: const Offset(0, 400));

void main() {
  testWidgets('save writes through providers.save and refreshes the list', (
    tester,
  ) async {
    final client = await _pump(tester);

    await tester.enterText(
      find.widgetWithText(TextField, 'Provider ID'),
      'p-new',
    );
    await selectKind(tester, 'OpenAI');
    await tester.enterText(find.widgetWithText(TextField, 'Model'), 'qwen');
    await tester.enterText(
      find.widgetWithText(TextField, 'Base URL'),
      'http://localhost:11434/v1',
    );
    await tester.enterText(
      find.widgetWithText(TextField, 'API key (write-only)'),
      'TOP-SECRET',
    );
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.save',
    );
    expect(saveCall.payload, <String, dynamic>{
      'id': 'p-new',
      'kind': 'open-ai-compatible',
      'model': 'qwen',
      'baseUrl': 'http://localhost:11434/v1',
      'enabled': true,
      'apiKey': 'TOP-SECRET',
      'rotateSecrets': true, // a typed key is the rotation opt-in
    });
    // The daemon returns its canonical id in the reply; the screen shows that.
    final status = find.text('Saved provider p1');
    await revealStatus(tester, status);
    expect(status, findsOneWidget);
    // Only the write path carries the key: never re-listed or echoed.
    expect(
      client.calls
          .where((c) => c.action != 'providers.save')
          .every((c) => !c.payload.toString().contains('TOP-SECRET')),
      isTrue,
    );
    expect(find.textContaining('TOP-SECRET'), findsNothing);
  });

  testWidgets('save validates the provider id before calling the daemon', (
    tester,
  ) async {
    final client = await _pump(tester);

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pump();

    expect(client.calls.where((c) => c.action == 'providers.save'), isEmpty);
    expect(find.text('Provider id and kind are required.'), findsOneWidget);

    await selectKind(tester, 'OpenAI');
    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), 'GEMINI');
    tester.widget<FilledButton>(find.widgetWithText(FilledButton, 'Save')).onPressed!();
    await tester.pumpAndSettle();
    expect(client.calls.where((c) => c.action == 'providers.save'), isEmpty);
    expect(client.calls.where((c) => c.action == 'providers.models'), isEmpty);
  });

  testWidgets('save RPC failure shows a sanitized error, no success status', (
    tester,
  ) async {
    final client = await _pump(tester);
    client.handler = (action, _) {
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{
          'providers': <Map<String, dynamic>>[],
        });
      }
      if (action == 'providers.registry') {
        return _ok(action, <String, dynamic>{
          'version': 1,
          'providers': _registryProviders(),
        });
      }
      return _err(
        action,
        'failed to POST https://api.openai.com/v1 (key sk-LEAKED)',
      );
    };

    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), 'p1');
    await selectKind(tester, 'Local server');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    final error = find.text('The daemon could not complete the request.');
    await revealStatus(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('https://api.openai.com'), findsNothing);
    expect(find.textContaining('Saved provider'), findsNothing);
  });

  testWidgets('retrying failed save keeps one provider row', (tester) async {
    final client = await _pump(tester);
    var saveAttempts = 0;
    var saved = false;
    client.handler = (action, _) {
      if (action == 'providers.save') {
        saveAttempts++;
        if (saveAttempts == 1) return _err(action, 'transient save failure');
        saved = true;
        return _ok(action, <String, dynamic>{'ok': true, 'id': 'p-openai'});
      }
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{
          'providers': saved
              ? <Map<String, dynamic>>[_seededProvider()]
              : <Map<String, dynamic>>[],
        });
      }
      if (action == 'providers.registry') {
        return _ok(action, <String, dynamic>{
          'version': 1,
          'providers': _registryProviders(),
        });
      }
      if (action == 'providers.models') {
        return _ok(action, <String, dynamic>{
          'providerId': 'p-openai',
          'models': <Map<String, dynamic>>[],
        });
      }
      return _ok(action, <String, dynamic>{'ok': true});
    };

    await tester.enterText(
      find.widgetWithText(TextField, 'Provider ID'),
      'p-openai',
    );
    await selectKind(tester, 'OpenAI');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();
    expect(saveAttempts, 1);
    expect(find.textContaining('Saved provider'), findsNothing);

    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();
    expect(saveAttempts, 2);
    expect(
      client.calls.where((c) => c.action == 'providers.save'),
      hasLength(2),
    );
    final status = find.text('Saved provider p-openai');
    await revealStatus(tester, status);
    expect(status, findsOneWidget);

    final row = find.text(
      'open-ai-compatible · gpt · https://api.openai.com/v1 · enabled',
    );
    await reveal(tester, row);
    expect(row, findsOneWidget);
  });

  testWidgets('failed save followed by corrected resubmission succeeds', (
    tester,
  ) async {
    final client = await _pump(tester);
    var saveAttempts = 0;
    client.handler = (action, payload) {
      if (action == 'providers.save') {
        saveAttempts++;
        if (saveAttempts == 1) return _err(action, 'transient save failure');
        return _ok(action, <String, dynamic>{'ok': true, 'id': 'p-fixed'});
      }
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{
          'providers': saveAttempts >= 2
              ? <Map<String, dynamic>>[
                  <String, dynamic>{
                    'id': 'p-fixed',
                    'kind': 'open-ai-compatible',
                    'model': 'qwen',
                    'baseUrl': 'https://api.openai.com/v1',
                    'enabled': true,
                  },
                ]
              : <Map<String, dynamic>>[],
        });
      }
      if (action == 'providers.registry') {
        return _ok(action, <String, dynamic>{
          'version': 1,
          'providers': _registryProviders(),
        });
      }
      if (action == 'providers.models') {
        return _ok(action, <String, dynamic>{
          'providerId': 'p-fixed',
          'models': <Map<String, dynamic>>[],
        });
      }
      return _ok(action, <String, dynamic>{'ok': true});
    };

    await tester.enterText(
      find.widgetWithText(TextField, 'Provider ID'),
      'p-fixed',
    );
    await selectKind(tester, 'OpenAI');
    final modelField = find.widgetWithText(TextField, 'Model');
    await tester.enterText(modelField, 'wrong-model');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();
    expect(saveAttempts, 1);
    final error = find.text('The daemon could not complete the request.');
    await revealStatus(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('Saved provider'), findsNothing);

    await tester.ensureVisible(modelField);
    await tester.enterText(modelField, 'qwen');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(saveAttempts, 2);
    final saves = client.calls
        .where((c) => c.action == 'providers.save')
        .toList();
    expect(saves, hasLength(2));
    expect(saves[0].payload?['model'], 'wrong-model');
    expect(saves[1].payload?['model'], 'qwen');
    expect(find.text('The daemon could not complete the request.'), findsNothing);
    final status = find.text('Saved provider p-fixed');
    await revealStatus(tester, status);
    expect(status, findsOneWidget);
  });

  testWidgets('delete writes through providers.delete and refreshes the list', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      initialProviderId: 'p-openai:*',
      providers: [
        {..._seededProvider(), 'updatedAt': 1700000000123},
        {..._seededProvider(), 'instanceId': 'work', 'isPrimary': true, 'updatedAt': 94},
      ],
    );
    expect(find.text('Editing p-openai:*'), findsOneWidget);
    tester
        .widget<OutlinedButton>(find.widgetWithText(OutlinedButton, 'Delete'))
        .onPressed!();
    await tester.pumpAndSettle();
    expect(find.textContaining('Delete instance p-openai:*?'), findsOneWidget);
    expect(client.calls.where((c) => c.action == 'providers.delete'), isEmpty);
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();

    expect(
      client.calls.singleWhere((c) => c.action == 'providers.delete').payload,
      {'expectedProviderId': 'p-openai:*', 'expectedUpdatedAt': 1700000000123},
    );
    expect(client.calls.where((c) => c.action == 'providers.list'), hasLength(2));
    expect(find.text('Deleted provider p-openai:*'), findsOneWidget);
    expect(find.text('Editing p-openai:*'), findsNothing);
  });

  testWidgets('delete RPC failure shows a sanitized error, no success status', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      initialProviderId: 'p-openai:lab',
      providers: [
        {..._seededProvider(), 'baseUrl': '', 'instanceId': 'lab', 'updatedAt': 42},
      ],
    );
    final model = find.widgetWithText(TextField, 'Model');
    await tester.enterText(model, 'unsaved-model');
    client.handler = (action, payload) {
      // An older host requires a legacy ID; a fallback request could delete
      // a replacement account without checking the reviewed revision.
      if (action == 'providers.delete' &&
          ['id', 'providerId', 'provider_id'].any(payload!.containsKey)) {
        return _ok(action, {'ok': true, 'deleted': true});
      }
      return _err(
        action,
        'missing id at https://api.openai.com/v1 (key sk-LEAKED)',
      );
    };

    tester
        .widget<OutlinedButton>(find.widgetWithText(OutlinedButton, 'Delete'))
        .onPressed!();
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(client.calls.singleWhere((c) => c.action == 'providers.delete').payload,
        {'expectedProviderId': 'p-openai:lab', 'expectedUpdatedAt': 42});
    expect(find.text('Editing p-openai:lab'), findsOneWidget);
    expect(tester.widget<TextField>(model).controller!.text, 'unsaved-model');
    expect(
      find.text('The daemon could not complete the request.'),
      findsOneWidget,
    );
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('https://api.openai.com'), findsNothing);
    expect(find.textContaining('Deleted provider'), findsNothing);
  });

  testWidgets('models RPC failure shows a sanitized error', (tester) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_seededProvider()],
    );
    client.handler = (action, _) {
      if (action == 'providers.models') {
        return _err(action, 'failed /etc/anima/config.toml key sk-LEAKED');
      }
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{
          'providers': <Map<String, dynamic>>[_seededProvider()],
        });
      }
      return _ok(action, <String, dynamic>{'ok': true});
    };

    final modelsButton = find.widgetWithText(OutlinedButton, 'Models');
    await reveal(tester, modelsButton);
    await tester.ensureVisible(modelsButton);
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(OutlinedButton, 'Models'));
    await tester.pumpAndSettle();

    final error = find.text('The daemon could not complete the request.');
    await revealStatus(tester, error);
    expect(error, findsOneWidget);
    expect(find.textContaining('sk-LEAKED'), findsNothing);
    expect(find.textContaining('/etc/anima'), findsNothing);
  });

  testWidgets('enable toggle saves a partial update without credentials', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[_seededProvider()],
    );

    final disableButton = find.widgetWithText(TextButton, 'Disable');
    await reveal(tester, disableButton);
    tester.widget<TextButton>(disableButton).onPressed!();
    await tester.pumpAndSettle();

    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.save',
    );
    // The daemon preserves the stored key on a partial update; sending an
    // empty key here would rotate or clear a managed credential.
    // rotateSecrets must also be absent so the daemon does not rotate.
    expect(saveCall.payload, <String, dynamic>{
      'id': 'p-openai',
      'instanceId': '*',
      'kind': 'open-ai-compatible',
      'enabled': false,
    });
    expect(
      saveCall.payload!.containsKey('rotateSecrets'),
      isFalse,
      reason: 'a toggle must not rotate a managed credential',
    );
    final status = find.text('Disabled provider p-openai');
    await reveal(tester, status, dragOffset: const Offset(0, 400));
    expect(status, findsOneWidget);
  });

  testWidgets('renders exactly the metadata the daemon supplies', (
    tester,
  ) async {
    // The daemon's list reply is the only source of tile text: the screen
    // projects id/kind/model/baseUrl/enabled/updatedAt and invents no status,
    // health, or validation field of its own. Extra keys in the reply are
    // ignored rather than decoded into a claim the daemon never made.
    await _pump(
      tester,
      providers: <Map<String, dynamic>>[
        <String, dynamic>{
          ..._seededProvider(),
          'validation': <String, dynamic>{
            'state': 'invalid',
            'message': 'bad key',
          },
          'isValid': true,
        },
      ],
    );

    final metadata = find.text(
      'open-ai-compatible · gpt · https://api.openai.com/v1 · enabled',
    );
    await reveal(tester, metadata);
    expect(metadata, findsOneWidget);
    expect(find.textContaining('invalid'), findsNothing);
    expect(find.textContaining('bad key'), findsNothing);

    // A save reports only what the daemon answered ({ok, id}) — the screen
    // adds no validation verdict of its own.
    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), 'p1');
    await selectKind(tester, 'Local server');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    final savedStatus = find.text('Saved provider p1');
    await reveal(tester, savedStatus, dragOffset: const Offset(0, 400));
    expect(savedStatus, findsOneWidget);
    expect(find.textContaining('invalid'), findsNothing);

    // Re-pump the same daemon row with no validation/isValid keys at all.
    // The unmount is required so a fresh State reissues providers.list; a
    // plain re-pump would reuse the old State and keep the previously supplied
    // verdict fields. The tile must still project the same metadata, and the
    // screen must not invent a validation verdict when none was supplied.
    await tester.pumpWidget(
      const MaterialApp(home: Scaffold(body: SizedBox.shrink())),
    );
    await _pump(tester, providers: <Map<String, dynamic>>[_seededProvider()]);

    final bareMetadata = find.text(
      'open-ai-compatible · gpt · https://api.openai.com/v1 · enabled',
    );
    await reveal(tester, bareMetadata);
    expect(bareMetadata, findsOneWidget);
    const verdicts = <String>[
      'invalid',
      'bad key',
      'valid',
      'validated',
      'unvalidated',
    ];
    for (final verdict in verdicts) {
      expect(
        find.textContaining(verdict),
        findsNothing,
        reason: 'screen invented validation verdict "$verdict" on the tile',
      );
    }

    // The same absence of an invented verdict must hold after a save.
    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), 'p1');
    await selectKind(tester, 'Local server');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    final bareSavedStatus = find.text('Saved provider p1');
    await reveal(tester, bareSavedStatus, dragOffset: const Offset(0, 400));
    expect(bareSavedStatus, findsOneWidget);
    for (final verdict in verdicts) {
      expect(
        find.textContaining(verdict),
        findsNothing,
        reason: 'screen invented validation verdict "$verdict" after Save',
      );
    }
  });

  testWidgets('provider tiles never render secret material', (tester) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[
        <String, dynamic>{
          ..._seededProvider(),
          // Even if a buggy daemon echoes a secret, the screen projects only
          // allowlisted metadata and never sends it on a subsequent RPC.
          'apiKey': 'sk-LEAKED',
        },
      ],
    );

    expect(find.textContaining('sk-'), findsNothing);
    expect(
      client.calls.every(
        (c) => c.action != 'providers.list' || c.payload == null,
      ),
      isTrue,
    );
    expect(
      client.calls
          .where((c) => c.action != 'providers.list')
          .every(
            (c) => !(c.payload?.toString().contains('sk-LEAKED') ?? false),
          ),
      isTrue,
    );
  });

  testWidgets('save without an API key omits the rotation opt-in', (
    tester,
  ) async {
    final client = await _pump(tester);

    await tester.enterText(find.widgetWithText(TextField, 'Provider ID'), 'p2');
    await selectKind(tester, 'OpenAI');
    // The picked definition's base URL default is applied; clear it so this
    // test asserts only that omitting the key omits the rotation opt-in.
    await tester.enterText(find.widgetWithText(TextField, 'Base URL'), '');
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.save',
    );
    expect(saveCall.payload, <String, dynamic>{
      'id': 'p2',
      'kind': 'open-ai-compatible',
      'model': '',
      'baseUrl': '',
      'enabled': true,
    });
    expect(saveCall.payload!.containsKey('apiKey'), isFalse);
    expect(saveCall.payload!.containsKey('rotateSecrets'), isFalse);
  });

  testWidgets(
    'definitions picker is fetched on demand and only chat rows set the kind',
    (tester) async {
      final client = await _pump(tester);

      // No registry fetch on boot: the picker runs only when opened.
      expect(
        client.calls.any((c) => c.action == 'providers.registry'),
        isFalse,
      );

      final browse = find.widgetWithText(OutlinedButton, 'Browse definitions');
      await reveal(tester, browse, dragOffset: const Offset(0, 400));
      await tester.ensureVisible(browse);
      await tester.pumpAndSettle();
      await tester.tap(browse);
      await tester.pumpAndSettle();
      expect(client.calls.any((c) => c.action == 'providers.registry'), isTrue);

      final picker = find.widgetWithText(
        DropdownButtonFormField<String>,
        'Definition',
      );
      await reveal(tester, picker, dragOffset: const Offset(0, 400));
      await tester.ensureVisible(picker);
      await tester.pumpAndSettle();
      await tester.tap(picker);
      await tester.pumpAndSettle();
      expect(find.text('OpenAI'), findsWidgets);
      expect(find.text('Local server'), findsWidgets);
      expect(find.text('Retired family'), findsNothing);
      expect(find.text('Retired adapter'), findsNothing);
      expect(find.text('Speech only'), findsNothing);
      expect(find.text('Whisper'), findsNothing);
      await tester.tap(find.text('Local server').last);
      await tester.pumpAndSettle();

      // A pick prefills the definition id when the id field is still empty.
      expect(
        tester
            .widget<TextField>(find.widgetWithText(TextField, 'Provider ID'))
            .controller!
            .text,
        'ollama',
      );
      final saveCall = <String, dynamic>{};
      await tester.enterText(
        find.widgetWithText(TextField, 'Provider ID'),
        'p3',
      );
      tester
          .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
          .onPressed!();
      await tester.pumpAndSettle();
      final call = client.calls.firstWhere((c) => c.action == 'providers.save');
      saveCall.addAll(call.payload ?? <String, dynamic>{});
      expect(saveCall['kind'], 'local-server');
    },
  );

  testWidgets('save does not report success when model validation fails', (
    tester,
  ) async {
    final client = await _pump(tester, providers: <Map<String, dynamic>>[]);
    client.handler = (action, payload) {
      if (action == 'providers.save') {
        return _ok(action, <String, dynamic>{'id': 'p-invalid'});
      }
      if (action == 'providers.models') {
        return _err(action, 'provider model discovery failed');
      }
      if (action == 'providers.list') {
        return _ok(action, <String, dynamic>{'providers': <dynamic>[]});
      }
      if (action == 'providers.registry') {
        return _ok(action, <String, dynamic>{
          'version': 1,
          'providers': _registryProviders(),
        });
      }
      return _ok(action, <String, dynamic>{});
    };
    await tester.enterText(
      find.widgetWithText(TextField, 'Provider ID'),
      'p-invalid',
    );
    await selectKind(tester, 'OpenAI');
    await tester.enterText(
      find.widgetWithText(TextField, 'Model'),
      'bad-model',
    );
    tester
        .widget<FilledButton>(find.widgetWithText(FilledButton, 'Save'))
        .onPressed!();
    await tester.pumpAndSettle();

    expect(
      client.calls.any((c) => c.action == 'providers.models'),
      isTrue,
      reason: 'the saved provider must be checked before claiming success',
    );
    expect(find.textContaining('Saved provider'), findsNothing);
    final error = find.textContaining(
      'The daemon could not complete the request.',
    );
    await revealStatus(tester, error);
    expect(error, findsWidgets);
  });

  testWidgets('the tile shows the updatedAt the daemon reports', (
    tester,
  ) async {
    // `providers.list` projects `ProviderInfo.updatedAt` (ms epoch) for every
    // row; the tile must surface it instead of dropping it on the floor.
    await _pump(
      tester,
      providers: <Map<String, dynamic>>[
        <String, dynamic>{..._seededProvider(), 'updatedAt': 1700000000000},
      ],
    );

    // 1700000000000 ms epoch is Nov 15, 2023 01:13 in the test locale.
    final tile = find.textContaining('updated Nov 15, 2023 01:13');
    await reveal(tester, tile);
    expect(tile, findsOneWidget);
  });

  testWidgets('set primary calls providers.save with setPrimary', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[
        <String, dynamic>{
          ..._seededProvider(),
          'instanceId': 'inst-1',
          'isPrimary': false,
        },
      ],
    );
    final btn = find.byKey(const Key('set-primary-inst-1'));
    await reveal(tester, btn);
    tester.widget<TextButton>(btn).onPressed!();
    await tester.pumpAndSettle();
    final saveCall = client.calls.firstWhere(
      (c) => c.action == 'providers.save',
    );
    expect(saveCall.payload!['setPrimary'], isTrue);
    expect(saveCall.payload!['instanceId'], 'inst-1');
  });

  testWidgets('delete instance calls providers.delete with instanceId', (
    tester,
  ) async {
    final client = await _pump(
      tester,
      providers: <Map<String, dynamic>>[
        <String, dynamic>{
          ..._seededProvider(),
          'instanceId': 'inst-2',
          'label': 'Second',
          'updatedAt': 52,
        },
        {..._seededProvider(), 'label': 'Second', 'updatedAt': 77},
      ],
    );
    final btn = find.byKey(const Key('delete-instance-inst-2'));
    await reveal(tester, btn);
    tester.widget<TextButton>(btn).onPressed!();
    await tester.pumpAndSettle();
    expect(find.textContaining('Second (p-openai:inst-2)'), findsOneWidget);
    expect(client.calls.where((c) => c.action == 'providers.delete'), isEmpty);
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    final deleteCall = client.calls.singleWhere(
      (c) => c.action == 'providers.delete',
    );
    expect(deleteCall.payload, <String, dynamic>{
      'expectedProviderId': 'p-openai:inst-2',
      'expectedUpdatedAt': 52,
    });

    await tester.pumpWidget(const SizedBox.shrink());
    final family = await _pump(tester, providers: [
      {..._seededProvider(), 'updated_at': 91},
      {..._seededProvider(), 'instanceId': 'work', 'isPrimary': true, 'updatedAt': 92},
    ]);
    final defaultButton = find.byKey(const Key('delete-instance-p-openai'));
    await reveal(tester, defaultButton);
    tester.widget<TextButton>(defaultButton).onPressed!();
    await tester.pumpAndSettle();
    await tester.tap(find.widgetWithText(FilledButton, 'Delete'));
    await tester.pumpAndSettle();
    expect(
      family.calls.singleWhere((c) => c.action == 'providers.delete').payload,
      {'expectedProviderId': 'p-openai:*', 'expectedUpdatedAt': 91},
    );
  });
}
