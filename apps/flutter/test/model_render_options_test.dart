// SPDX-License-Identifier: MIT

// Unit + widget coverage for the daemon-backed VRM render options
// (`settings/positioning`): clamping/defaults in the pure parsers, the
// method-channel wire shape for `load`/`setOptions`, and NativeModelSurface
// forwarding, placement Transform and live `settings.changed` updates.
// No GPU, no daemon, no platform channel beyond mocks.

import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_render_options.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/ui/model_stage.dart';

import 'support/fakes.dart';

const _asset = ResolvedModelAsset(
  path: '/models/test.spine',
  source: 'file',
  originalValue: '/models/test.spine',
  fingerprint: 'synthetic',
  byteLength: 3,
);

class _InMemoryResolver extends ModelAssetResolver {
  _InMemoryResolver(this.file) : super(cacheDirectory: Directory.systemTemp);
  final File file;
  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: file.absolute.path,
        source: 'file',
        originalValue: file.path,
        fingerprint: 'synthetic',
        byteLength: 3,
      );
}

/// Client double serving per-section settings maps, optionally throwing.
class _SettingsClient extends FakeChatClient {
  _SettingsClient(this.sections, {this.throwOnGet = false});

  final Map<String, Map<String, dynamic>> sections;
  final bool throwOnGet;
  final List<String> requestedSections = <String>[];

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    requestedSections.add(section);
    if (throwOnGet) throw StateError('settings unavailable');
    return sections[section] ?? const <String, dynamic>{};
  }
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('parseVrmPlacement', () {
    test('reads positioning.models[key]', () {
      expect(
        parseVrmPlacement({
          'models': {
            'hero': {'x': 5, 'y': 6, 'scale': 2},
          },
        }, modelKey: 'hero'),
        const ModelPlacement(x: 5, y: 6, scale: 2),
      );
    });

    test('falls back to identity without a matching entry', () {
      expect(parseVrmPlacement(null), const ModelPlacement.identity());
      expect(
        parseVrmPlacement({}, modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
      expect(
        parseVrmPlacement({
          'models': {
            'other': {'x': 1, 'y': 1, 'scale': 1},
          },
        }, modelKey: 'hero'),
        const ModelPlacement.identity(),
      );
    });
  });

  group('settingsSectionForKind', () {
    test('returns null for every kind: VRM has no render section', () {
      for (final kind in ModelKind.values) {
        expect(settingsSectionForKind(kind), isNull, reason: kind.name);
      }
      expect(ModelKind.values, hasLength(3));
    });
  });

  group('ModelPlacement.parse edge cases', () {
    test('non-map inputs fall back to identity', () {
      for (final raw in <Object?>[
        null,
        42,
        'place',
        <int>[1, 2],
        true,
      ]) {
        expect(ModelPlacement.parse(raw), const ModelPlacement.identity());
        expect(ModelPlacement.parse(raw).isIdentity, isTrue);
      }
    });

    test('NaN and infinities fall back per axis', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': double.nan,
          'y': double.infinity,
          'scale': double.negativeInfinity,
        }),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': double.nan,
          'y': 5,
          'scale': 2,
        }),
        const ModelPlacement(x: 0, y: 5, scale: 2),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': 10,
          'y': double.infinity,
          'scale': double.nan,
        }),
        const ModelPlacement(x: 10, y: 0, scale: 1.0),
      );
    });

    test('string, bool and list axis values fall back per axis', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': '42',
          'y': true,
          'scale': '2',
        }),
        const ModelPlacement.identity(),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': '42',
          'y': 3,
          'scale': <int>[2],
        }),
        const ModelPlacement(x: 0, y: 3, scale: 1.0),
      );
    });

    test('int axes convert to double and missing axes fall back', () {
      final placement = ModelPlacement.parse(<String, dynamic>{
        'x': 5,
        'scale': 2,
      });
      expect(placement, const ModelPlacement(x: 5, y: 0, scale: 2));
      expect(placement.x, 5.0);
      expect(placement.scale, 2.0);
    });

    test('clamps x/y to +-100000 and scale to 0.1..8.0', () {
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': -100001,
          'y': 100001,
          'scale': 0,
        }),
        const ModelPlacement(x: -100000, y: 100000, scale: 0.1),
      );
      expect(
        ModelPlacement.parse(<String, dynamic>{
          'x': 100000,
          'y': -100000,
          'scale': 8.0,
        }),
        const ModelPlacement(x: 100000, y: -100000, scale: 8.0),
      );
      expect(ModelPlacement.parse(<String, dynamic>{'scale': 9}).scale, 8.0);
      expect(ModelPlacement.parse(<String, dynamic>{'scale': 0.1}).scale, 0.1);
      expect(ModelPlacement.parse(<String, dynamic>{'scale': 0.05}).scale, 0.1);
    });

    test('equality, hashCode, toString and isIdentity', () {
      const identity = ModelPlacement.identity();
      expect(identity.isIdentity, isTrue);
      expect(const ModelPlacement(x: 0, y: 0, scale: 1.0), identity);
      expect(
        const ModelPlacement(x: 0, y: 0, scale: 1.0).hashCode,
        identity.hashCode,
      );
      expect(ModelPlacement.parse(<String, dynamic>{}), identity);
      expect(const ModelPlacement(x: 1, y: 0, scale: 1.0).isIdentity, isFalse);
      expect(const ModelPlacement(x: 0, y: 0, scale: 2).isIdentity, isFalse);
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3) ==
            const ModelPlacement(x: 1, y: 2, scale: 3),
        isTrue,
      );
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3) ==
            const ModelPlacement(x: 1, y: 2, scale: 4),
        isFalse,
      );
      expect(
        const ModelPlacement(x: 1, y: 2, scale: 3).toString(),
        'ModelPlacement(x: 1.0, y: 2.0, scale: 3.0)',
      );
      expect(identity.toString(), 'ModelPlacement(x: 0.0, y: 0.0, scale: 1.0)');
    });
  });

  group('parsers reject non-finite, string and malformed sections', () {
    test('parseVrmPlacement: malformed positioning yields identity', () {
      for (final positioning in <Map<String, dynamic>?>[
        <String, dynamic>{
          'models': <dynamic>[1],
        },
        <String, dynamic>{'models': null},
        <String, dynamic>{'models': 42},
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 42},
        },
        <String, dynamic>{
          'models': <String, dynamic>{'hero': 'hero'},
        },
        <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{
              'x': '5',
              'y': double.negativeInfinity,
              'scale': double.nan,
            },
          },
        },
      ]) {
        expect(
          parseVrmPlacement(positioning, modelKey: 'hero'),
          const ModelPlacement.identity(),
        );
      }
      // No modelKey: even a well-formed entry is not selected.
      expect(
        parseVrmPlacement(<String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 5, 'y': 6, 'scale': 2},
          },
        }),
        const ModelPlacement.identity(),
      );
    });
  });

  group('MethodChannelModelBackend options wire shape', () {
    const channelName = '${kAnimaRenderChannelPrefix}vrm-options';
    const channel = MethodChannel(channelName);
    final messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    final calls = <MethodCall>[];

    setUp(() {
      calls.clear();
      messenger.setMockMethodCallHandler(channel, (call) async {
        calls.add(call);
        if (call.method == 'load') {
          return <String, dynamic>{'handle': 'h-1', 'textureId': 7};
        }
        return null;
      });
    });

    tearDown(() {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    });

    test('load with options sends optionsJson and maxFps', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.vrm,
        channelName,
        channel: channel,
      );
      final options = <String, dynamic>{'maxFps': 60, 'renderScale': 2.0};
      await backend.load(_asset, options: options);

      expect(calls, hasLength(1));
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['path'], _asset.path);
      expect(args['source'], _asset.source);
      expect(jsonDecode(args['optionsJson'] as String), options);
      expect(args['maxFps'], 60);
    });

    test('load without a maxFps key omits the rate-limiter argument', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.vrm,
        channelName,
        channel: channel,
      );
      await backend.load(_asset, options: {'renderScale': 2.0});

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['maxFps'], isNull);
      expect(jsonDecode(args['optionsJson'] as String), <String, dynamic>{
        'renderScale': 2.0,
      });
    });

    test('load without options sends only path and source', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.vrm,
        channelName,
        channel: channel,
      );
      await backend.load(_asset);

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.keys.toSet(), <String>{'path', 'source'});
    });

    test('setOptions sends handle, optionsJson and maxFps', () async {
      final backend = MethodChannelModelBackend(
        ModelKind.vrm,
        channelName,
        channel: channel,
      );
      await backend.setOptions(
        const NativeModelHandle('h-1', textureId: 7),
        <String, dynamic>{'maxFps': 24, 'renderScale': 1.5},
      );

      expect(calls.single.method, 'setOptions');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args['handle'], 'h-1');
      expect(jsonDecode(args['optionsJson'] as String), <String, dynamic>{
        'maxFps': 24,
        'renderScale': 1.5,
      });
      expect(args['maxFps'], 24);
    });
  });

  group('NativeModelSurface render options', () {
    late Directory temp;
    late File file;
    late RecordingModelBackend backend;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('render-options-test-');
      file = File('${temp.path}${Platform.pathSeparator}model.vrm')
        ..writeAsBytesSync(<int>[1, 2, 3]);
      backend = RecordingModelBackend(ModelKind.vrm);
    });

    tearDown(() async {
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    DisplayModel vrmModel() => DisplayModel(
      kind: ModelKind.vrm,
      asset: ModelAssetRef(
        kind: ModelKind.vrm,
        source: 'file',
        value: file.path,
      ),
      displayModelId: 'hero',
    );

    Future<void> pumpSurface(
      WidgetTester tester,
      DaemonClient client, {
      DisplayModel? model,
    }) async {
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: NativeModelSurface(
              client: client,
              model: model ?? vrmModel(),
              backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
                ModelKind.vrm: backend,
              }),
              resolver: _InMemoryResolver(file),
            ),
          ),
        ),
      );
      await tester.pump();
      for (var i = 0; i < 3; i++) {
        await tester.runAsync(() async {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        });
        await tester.pump();
      }
      for (var i = 0; i < 10; i++) {
        await tester.pump(const Duration(milliseconds: 10));
      }
    }

    testWidgets(
      'reads positioning before load and wraps Texture in Transform',
      (tester) async {
        final client = _SettingsClient(<String, Map<String, dynamic>>{
          'positioning': <String, dynamic>{
            'models': <String, dynamic>{
              'hero': <String, dynamic>{'x': 12, 'y': -8, 'scale': 1.5},
            },
          },
        });
        addTearDown(client.dispose);

        await pumpSurface(tester, client);

        expect(client.requestedSections, contains('positioning'));
        expect(backend.loaded, hasLength(1));
        expect(backend.lastLoadOptions, isNull);
        expect(find.byType(Texture), findsOneWidget);
        final transform = find.ancestor(
          of: find.byType(Texture),
          matching: find.byType(Transform),
        );
        expect(transform, findsWidgets);
        final translate = tester.widgetList<Transform>(find.byType(Transform));
        expect(
          translate.any((t) => t.transform.getTranslation().x == 12),
          isTrue,
        );
      },
    );

    testWidgets('settings.changed for positioning updates placement', (
      tester,
    ) async {
      final client = _SettingsClient(<String, Map<String, dynamic>>{
        'positioning': <String, dynamic>{
          'models': <String, dynamic>{
            'hero': <String, dynamic>{'x': 1, 'y': 1, 'scale': 1},
          },
        },
      });
      addTearDown(client.dispose);
      await pumpSurface(tester, client);
      expect(backend.optionsUpdates, isEmpty);

      // Live edit: new placement, then the daemon event.
      client.sections['positioning'] = <String, dynamic>{
        'models': <String, dynamic>{
          'hero': <String, dynamic>{'x': 40, 'y': -20, 'scale': 2.0},
        },
      };
      client.emitEvent(
        const GatewayEventFrame(
          topic: EventTopic.settingsChanged,
          rawTopic: 'settings.changed',
          data: <String, dynamic>{'section': 'positioning'},
        ),
      );
      await tester.pump();
      for (var i = 0; i < 3; i++) {
        await tester.runAsync(() async {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        });
        await tester.pump();
      }

      expect(backend.optionsUpdates, hasLength(1));
      expect(backend.optionsUpdates.single, isEmpty);
      final translates = tester
          .widgetList<Transform>(find.byType(Transform))
          .toList();
      expect(
        translates.any((t) => t.transform.getTranslation().x == 40),
        isTrue,
      );

      // A retired kind section no longer triggers a refresh.
      client.sections['positioning'] = <String, dynamic>{
        'models': <String, dynamic>{
          'hero': <String, dynamic>{'x': 0, 'y': 0, 'scale': 1},
        },
      };
      client.emitEvent(
        const GatewayEventFrame(
          topic: EventTopic.settingsChanged,
          rawTopic: 'settings.changed',
          data: <String, dynamic>{'section': 'spine'},
        ),
      );
      await tester.pump();
      for (var i = 0; i < 3; i++) {
        await tester.runAsync(() async {
          await Future<void>.delayed(const Duration(milliseconds: 10));
        });
        await tester.pump();
      }
      expect(backend.optionsUpdates, hasLength(1));
    });

    testWidgets('a failed native load renders the loud error state', (
      tester,
    ) async {
      backend.onLoad = (asset) async => throw const ModelBackendException(
        'load-failed',
        'airi_render_load failed',
      );
      final client = _SettingsClient(<String, Map<String, dynamic>>{});
      addTearDown(client.dispose);

      await pumpSurface(tester, client);

      expect(find.byIcon(Icons.error_outline), findsOneWidget);
      expect(find.textContaining('airi_render_load failed'), findsOneWidget);
    });

    testWidgets(
      'fail-soft when settingsGet throws: still loads with defaults',
      (tester) async {
        final client = _SettingsClient(
          const <String, Map<String, dynamic>>{},
          throwOnGet: true,
        );
        addTearDown(client.dispose);

        await pumpSurface(tester, client);

        expect(backend.loaded, hasLength(1));
        expect(backend.lastLoadOptions, isNull);
        expect(find.byType(Texture), findsOneWidget);
        expect(find.byIcon(Icons.error_outline), findsNothing);
      },
    );
  });
}
