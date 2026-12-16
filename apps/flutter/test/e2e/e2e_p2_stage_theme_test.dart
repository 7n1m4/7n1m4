// SPDX-License-Identifier: MIT

// Wave-4 P2 Red→Green regression test suite covering:
// - P2-5: Sticker spawn cancel vs "Until removed" sentinel in StickerSpawnButton
// - P2-4: ModelStageRuntime clear()/load() generation races and throwing dispose
// - P2-4: MethodChannelModelBackend.dispose idempotency on invalid-handle
// - P2-5: AnimaApp live settings.changed ('theme') reload & out-of-order guard

import 'dart:async';
import 'dart:io';

import 'package:anima_control/app.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/onboarding/first_run_gate.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stickers/sticker_overlay.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/theme/app_theme.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter/services.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';
import '../support/mock_daemon_server.dart';

DisplayModel _vrm(String path) => DisplayModel(
  kind: ModelKind.vrm,
  asset: ModelAssetRef(kind: ModelKind.vrm, source: 'file', value: path),
);

Future<Directory> _noSceneLibrary() async =>
    throw StateError('scene library unavailable in tests');

/// Recording backend with an injectable [onDispose] hook for race/error tests.
class _ControllableBackend extends RecordingModelBackend {
  _ControllableBackend(super.kind);

  Future<void> Function(NativeModelHandle handle)? onDispose;

  @override
  Future<void> dispose(NativeModelHandle handle) async {
    await onDispose?.call(handle);
    await super.dispose(handle);
  }
}

/// Asset resolver that counts every [resolve] invocation per model path.
class _CountingResolver extends ModelAssetResolver {
  _CountingResolver({required super.cacheDirectory});

  final List<String> resolvedValues = <String>[];

  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) {
    resolvedValues.add(model.asset?.value ?? '');
    return super.resolve(model);
  }
}

/// Fake client allowing per-request [Completer] control over `settingsGet('theme')`.
class _QueuedThemeClient extends FakeChatClient {
  _QueuedThemeClient() {
    onCall = (action, _) =>
        RpcReply(action: action, ok: true, data: const <String, dynamic>{});
  }

  final List<Completer<Map<String, dynamic>>> themeCompleters =
      <Completer<Map<String, dynamic>>>[];
  Map<String, dynamic> immediateTheme = const <String, dynamic>{};
  bool queueThemeReads = false;
  int themeGetCount = 0;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) {
    if (section == 'theme') {
      themeGetCount++;
      if (queueThemeReads) {
        final completer = Completer<Map<String, dynamic>>();
        themeCompleters.add(completer);
        return completer.future;
      }
      return Future<Map<String, dynamic>>.value(immediateTheme);
    }
    return Future<Map<String, dynamic>>.value(const <String, dynamic>{});
  }
}

GatewayEventFrame _event(
  EventTopic topic,
  String rawTopic,
  Map<String, dynamic> data,
) => GatewayEventFrame(topic: topic, rawTopic: rawTopic, data: data);

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  group('Bug 1 (P2-5): StickerSpawnButton cancel vs Until removed', () {
    FakeChatClient stickerClient() {
      final client = FakeChatClient();
      client.onCall = (action, payload) => RpcReply(
        action: action,
        ok: true,
        data: <String, dynamic>{
          'stickers': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'cat',
              'name': 'Cat',
              'size': 70,
              'createdAt': 0,
              'updatedAt': 0,
            },
          ],
        },
      );
      return client;
    }

    testWidgets(
      'dismissing the duration dialog cancels spawn without calling onSpawn',
      (tester) async {
        final client = stickerClient();
        addTearDown(client.dispose);
        final spawned = <(String, Duration?)>[];

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: StickerSpawnButton(
                client: client,
                onSpawn: (id, duration) => spawned.add((id, duration)),
              ),
            ),
          ),
        );

        await tester.tap(find.byKey(const Key('sticker-spawn-button')));
        await tester.pumpAndSettle();
        await tester.tap(find.byKey(const ValueKey<String>('sticker-spawn-cat')));
        await tester.pumpAndSettle();
        expect(find.text('How long should it stay?'), findsOneWidget);

        // Dismiss the duration dialog via the modal barrier.
        await tester.tapAt(const Offset(5, 5));
        await tester.pumpAndSettle();

        expect(
          spawned,
          isEmpty,
          reason: 'cancelling duration dialog must not spawn a forever sticker',
        );
        final btn = tester.widget<IconButton>(
          find.byKey(const Key('sticker-spawn-button')),
        );
        expect(btn.onPressed, isNotNull);
      },
    );

    testWidgets(
      'picking Until removed spawns with null duration while timed options pass Duration',
      (tester) async {
        final client = stickerClient();
        addTearDown(client.dispose);
        final spawned = <(String, Duration?)>[];

        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: StickerSpawnButton(
                client: client,
                onSpawn: (id, duration) => spawned.add((id, duration)),
              ),
            ),
          ),
        );

        Future<void> pickWithDurationKey(Key durationKey) async {
          await tester.tap(find.byKey(const Key('sticker-spawn-button')));
          await tester.pumpAndSettle();
          await tester.tap(
            find.byKey(const ValueKey<String>('sticker-spawn-cat')),
          );
          await tester.pumpAndSettle();
          await tester.tap(find.byKey(durationKey));
          await tester.pumpAndSettle();
        }

        await pickWithDurationKey(const Key('sticker-duration-none'));
        await pickWithDurationKey(const Key('sticker-duration-60'));
        await pickWithDurationKey(const Key('sticker-duration-300'));

        expect(spawned, <(String, Duration?)>[
          ('cat', null),
          ('cat', kStickerDefaultDuration),
          ('cat', const Duration(seconds: 300)),
        ]);
      },
    );
  });

  group('Bug 2 (P2-4): ModelStageRuntime clear()/load() generation races', () {
    late Directory temp;
    late File modelA;
    late File modelB;
    late File modelC;
    late _ControllableBackend backend;
    late _CountingResolver resolver;
    late List<ModelStageSnapshot> snapshots;
    late ModelStageRuntime runtime;

    setUp(() async {
      temp = await Directory.systemTemp.createTemp('p2-runtime-race-');
      modelA = File('${temp.path}/a.vrm')..writeAsBytesSync(<int>[1]);
      modelB = File('${temp.path}/b.vrm')..writeAsBytesSync(<int>[2]);
      modelC = File('${temp.path}/c.vrm')..writeAsBytesSync(<int>[3]);
      backend = _ControllableBackend(ModelKind.vrm);
      resolver = _CountingResolver(cacheDirectory: temp);
      snapshots = <ModelStageSnapshot>[];
      runtime = ModelStageRuntime(
        resolver: resolver,
        backends: ModelBackendRegistry(<ModelKind, ModelBackend>{
          ModelKind.vrm: backend,
        }),
        onChanged: snapshots.add,
      );
    });

    tearDown(() async {
      backend.onDispose = null;
      await runtime.dispose();
      await backend.progressController.close();
      if (await temp.exists()) await temp.delete(recursive: true);
    });

    test(
      'stale clear() whose dispose finishes after a newer load() never overwrites ready(handleB)',
      () async {
        await runtime.load(_vrm(modelA.path));
        final handleA = runtime.snapshot.handle!;
        expect(runtime.snapshot.status, ModelStageStatus.ready);

        final disposeEntered = Completer<void>();
        final disposeGate = Completer<void>();
        backend.onDispose = (handle) async {
          if (handle.id == handleA.id) {
            disposeEntered.complete();
            await disposeGate.future;
          }
        };

        final clearFuture = runtime.clear();
        await disposeEntered.future;

        // While clear()'s dispose(handleA) is still pending, load modelB to completion.
        await runtime.load(_vrm(modelB.path));
        final handleB = runtime.snapshot.handle!;
        expect(handleB.id, isNot(handleA.id));
        expect(runtime.snapshot.status, ModelStageStatus.ready);

        // Drive lip-sync on handleB to verify stale clear() also does not wipe sink state.
        await runtime.lipSync(
          const LipSyncRmsData(actorId: 'pet', level: 0.6, seq: 10, tsMs: 1000),
        );
        final snapshotCountBeforeRelease = snapshots.length;

        // Now complete the earlier clear()'s dispose future.
        disposeGate.complete();
        await clearFuture;

        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(runtime.snapshot.handle?.id, handleB.id);
        expect(
          snapshots.length,
          snapshotCountBeforeRelease,
          reason: 'stale clear() must not publish none over ready(handleB)',
        );
      },
    );

    test(
      'clear() racing during load() _clearHandle() stops stale load() before resolving',
      () async {
        await runtime.load(_vrm(modelA.path));
        final handleA = runtime.snapshot.handle!;
        resolver.resolvedValues.clear();
        snapshots.clear();

        final disposeEntered = Completer<void>();
        final disposeGate = Completer<void>();
        backend.onDispose = (handle) async {
          if (handle.id == handleA.id) {
            disposeEntered.complete();
            await disposeGate.future;
          }
        };

        final loadBFuture = runtime.load(_vrm(modelB.path));
        await disposeEntered.future;

        // Clear wins while load(modelB) is still awaiting dispose(handleA).
        await runtime.clear();
        expect(runtime.snapshot.status, ModelStageStatus.none);
        final statusesAfterClear = snapshots.map((s) => s.status).toList();
        expect(statusesAfterClear, <ModelStageStatus>[ModelStageStatus.none]);

        disposeGate.complete();
        await loadBFuture;

        expect(
          resolver.resolvedValues,
          isEmpty,
          reason: 'superseded load() must bail before calling _resolver.resolve',
        );
        expect(runtime.snapshot.status, ModelStageStatus.none);
        expect(runtime.snapshot.handle, isNull);
        expect(
          snapshots.map((s) => s.status).toList(),
          <ModelStageStatus>[ModelStageStatus.none],
          reason: 'superseded load() must not emit resolving after clear()',
        );
      },
    );

    test(
      'newer load(modelC) racing during load(modelB) _clearHandle() is never overwritten by stale load(modelB)',
      () async {
        await runtime.load(_vrm(modelA.path));
        final handleA = runtime.snapshot.handle!;
        resolver.resolvedValues.clear();

        final disposeEntered = Completer<void>();
        final disposeGate = Completer<void>();
        backend.onDispose = (handle) async {
          if (handle.id == handleA.id) {
            disposeEntered.complete();
            await disposeGate.future;
          }
        };

        final loadBFuture = runtime.load(_vrm(modelB.path));
        await disposeEntered.future;

        await runtime.load(_vrm(modelC.path));
        final handleC = runtime.snapshot.handle!;
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        final snapshotCountBeforeRelease = snapshots.length;

        disposeGate.complete();
        await loadBFuture;

        expect(resolver.resolvedValues, <String>[modelC.path]);
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(runtime.snapshot.handle?.id, handleC.id);
        expect(snapshots.length, snapshotCountBeforeRelease);
      },
    );

    test(
      'throwing backend.dispose during clear() or replacement load() does not wedge state',
      () async {
        await runtime.load(_vrm(modelA.path));
        backend.onDispose = (_) async {
          throw const ModelBackendException('native-boom', 'dispose crashed');
        };

        await expectLater(runtime.clear(), completes);
        expect(runtime.snapshot.status, ModelStageStatus.none);
        expect(runtime.snapshot.handle, isNull);

        await runtime.load(_vrm(modelA.path));
        expect(runtime.snapshot.status, ModelStageStatus.ready);

        // Replacement load with throwing dispose of previous handle must still load modelB.
        await expectLater(runtime.load(_vrm(modelB.path)), completes);
        expect(runtime.snapshot.status, ModelStageStatus.ready);
        expect(runtime.snapshot.asset?.path, modelB.path);
      },
    );
  });

  group('Bug 3 (P2-4): MethodChannelModelBackend.dispose idempotency', () {
    final channels = <MethodChannel>[];
    late TestDefaultBinaryMessenger messenger;

    setUp(() {
      messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
    });

    tearDown(() {
      for (final channel in channels) {
        messenger.setMockMethodCallHandler(channel, null);
        channel.setMethodCallHandler(null);
      }
      channels.clear();
    });

    MethodChannelModelBackend makeBackend(
      String suffix,
      Future<dynamic> Function(MethodCall call) handler,
    ) {
      final name = '${kAnimaRenderChannelPrefix}p2-$suffix';
      final channel = MethodChannel(name);
      channels.add(channel);
      messenger.setMockMethodCallHandler(channel, handler);
      return MethodChannelModelBackend(ModelKind.vrm, name, channel: channel);
    }

    test(
      'double dispose(handle) completes as no-op when native returns invalid-handle on second call',
      () async {
        final liveHandles = <String>{'h-1'};
        final disposeCalls = <String>[];
        final backend = makeBackend('dispose-idempotent', (call) async {
          expect(call.method, 'dispose');
          final id = (call.arguments as Map<dynamic, dynamic>)['handle'] as String;
          disposeCalls.add(id);
          if (!liveHandles.remove(id)) {
            throw PlatformException(
              code: 'invalid-handle',
              message: 'Unknown model handle: $id',
            );
          }
          return null;
        });

        const handle = NativeModelHandle('h-1', textureId: 7);
        await expectLater(backend.dispose(handle), completes);
        await expectLater(backend.dispose(handle), completes);

        expect(
          disposeCalls,
          <String>['h-1', 'h-1'],
          reason: 'underlying platform dispose call must be made both times',
        );
      },
    );

    test(
      'dispose still propagates real native errors and MissingPluginException',
      () async {
        const handle = NativeModelHandle('h-err', textureId: 8);

        final nativeErrBackend = makeBackend('dispose-native-err', (call) async {
          throw PlatformException(code: 'gpu-error', message: 'context lost');
        });
        await expectLater(
          nativeErrBackend.dispose(handle),
          throwsA(
            isA<ModelBackendException>().having((e) => e.code, 'code', 'gpu-error'),
          ),
        );

        final missingBackend = makeBackend('dispose-missing', (call) async {
          throw MissingPluginException('not registered');
        });
        await expectLater(
          missingBackend.dispose(handle),
          throwsA(
            isA<ModelBackendException>().having(
              (e) => e.code,
              'code',
              'runtime-unavailable',
            ),
          ),
        );
      },
    );
  });

  group('Bug 4 (P2-5): AnimaApp live settings.changed for theme', () {
    ThemeData appTheme(WidgetTester tester) =>
        tester.widget<MaterialApp>(find.byType(MaterialApp)).theme!;

    testWidgets(
      'live settings.changed for theme updates MaterialApp.theme without reconnect and ignores other sections/topics',
      (tester) async {
        final client = _QueuedThemeClient()
          ..immediateTheme = const <String, dynamic>{
            'dark': false,
            'hue': 220.44,
          };
        client.emitStatus(DaemonConnectionState.connected);
        addTearDown(client.dispose);

        // Use FirstRunDecision.onboard so SettingsScreen is not mounted and
        // AnimaApp is the sole caller of settingsGet('theme').
        await tester.pumpWidget(
          AnimaApp(
            client: client,
            firstRunDecision: FirstRunDecision.onboard,
            sceneStorageDirectoryProvider: _noSceneLibrary,
          ),
        );
        await tester.pump();
        await tester.pump();

        expect(appTheme(tester).colorScheme.brightness, Brightness.light);
        final readsAfterInit = client.themeGetCount;
        expect(readsAfterInit, 1);

        // Unrelated settings section must be ignored.
        client.emitEvent(
          _event(EventTopic.settingsChanged, 'settings.changed', const <String, dynamic>{
            'section': 'captions',
          }),
        );
        // Unrelated event topic with section='theme' must also be ignored.
        client.emitEvent(
          _event(EventTopic.statusChanged, 'status.changed', const <String, dynamic>{
            'section': 'theme',
          }),
        );
        await tester.pump();
        expect(client.themeGetCount, readsAfterInit);

        // Live settings.changed for 'theme' updates MaterialApp.theme without reconnect.
        client.immediateTheme = const <String, dynamic>{
          'dark': true,
          'hue': 10.0,
        };
        client.emitEvent(
          _event(EventTopic.settingsChanged, 'settings.changed', const <String, dynamic>{
            'section': 'theme',
          }),
        );
        await tester.pump();
        await tester.pump();

        expect(client.themeGetCount, readsAfterInit + 1);
        final updated = appTheme(tester);
        expect(updated.colorScheme.brightness, Brightness.dark);
        expect(
          updated.colorScheme.primary,
          AppTheme.fromSettings(const <String, dynamic>{
            'dark': true,
            'hue': 10.0,
          }).colorScheme.primary,
        );

        // Disposing AnimaApp unsubscribes its event listener.
        await tester.pumpWidget(const SizedBox.shrink());
        final readsBeforePostDisposeEvent = client.themeGetCount;
        client.emitEvent(
          _event(EventTopic.settingsChanged, 'settings.changed', const <String, dynamic>{
            'section': 'theme',
          }),
        );
        await tester.pump();
        expect(client.themeGetCount, readsBeforePostDisposeEvent);
      },
    );

    testWidgets(
      'out-of-order settingsGet(theme) reply cannot overwrite a newer live reload',
      (tester) async {
        final client = _QueuedThemeClient()..queueThemeReads = true;
        client.emitStatus(DaemonConnectionState.connected);
        addTearDown(client.dispose);

        await tester.pumpWidget(
          AnimaApp(
            client: client,
            firstRunDecision: FirstRunDecision.onboard,
            sceneStorageDirectoryProvider: _noSceneLibrary,
          ),
        );
        await tester.pump();
        expect(client.themeCompleters, hasLength(1));
        final firstReq = client.themeCompleters[0];

        // Trigger a newer live reload while the first request is still in flight.
        client.emitEvent(
          _event(EventTopic.settingsChanged, 'settings.changed', const <String, dynamic>{
            'section': 'theme',
          }),
        );
        await tester.pump();
        expect(client.themeCompleters, hasLength(2));
        final secondReq = client.themeCompleters[1];

        // Newer response lands first (light theme).
        secondReq.complete(const <String, dynamic>{'dark': false, 'hue': 120.0});
        await tester.pump();
        await tester.pump();
        expect(appTheme(tester).colorScheme.brightness, Brightness.light);

        // Stale first response arrives later (dark theme) — must be dropped!
        firstReq.complete(const <String, dynamic>{'dark': true, 'hue': 220.44});
        await tester.pump();
        await tester.pump();
        expect(
          appTheme(tester).colorScheme.brightness,
          Brightness.light,
          reason: 'older out-of-order theme reply must not clobber newer reload',
        );
      },
    );

    testWidgets(
      'end-to-end MockDaemonServer settings.set(theme) updates AnimaApp live over WebSocket',
      (tester) async {
        final env = (await tester.runAsync(createConnectedMockClient))!;
        final client = env.client;
        addTearDown(client.dispose);

        await tester.pumpWidget(
          AnimaApp(
            client: client,
            firstRunDecision: FirstRunDecision.onboard,
            sceneStorageDirectoryProvider: _noSceneLibrary,
          ),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 30)));
        await tester.pump();
        expect(appTheme(tester).colorScheme.brightness, Brightness.dark);

        // Changing theme via daemon settings.set emits settings.changed {section: 'theme'}.
        await tester.runAsync(
          () => client.settingsSet('theme', const <String, dynamic>{
            'dark': false,
            'hue': 30.0,
          }),
        );
        await tester.runAsync(() => Future<void>.delayed(const Duration(milliseconds: 40)));
        await tester.pump();
        await tester.pump();

        expect(appTheme(tester).colorScheme.brightness, Brightness.light);
      },
    );
  });
}
