// SPDX-License-Identifier: MIT

// W231 (L24): MethodChannelModelBackend branches the existing importers
// leave uncovered — platform-initiated calls that are not `onLoadProgress`,
// `setOptions` PlatformExceptions coded `not-implemented`/`unimplemented`,
// and `load` with null options going through `_maxFpsOf(null)`. Everything
// runs against a mock method channel; no native renderer is involved.

import 'package:flutter/services.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/ui/model_stage.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const asset = ResolvedModelAsset(
    path: '/models/w231.vrm',
    source: 'file',
    originalValue: '/models/w231.vrm',
    fingerprint: 'w231',
    byteLength: 3,
  );

  final channels = <MethodChannel>[];
  final calls = <MethodCall>[];
  late TestDefaultBinaryMessenger messenger;

  /// A backend whose channel records every outgoing call and, when
  /// [handler] is given, answers through it (or fails through it).
  MethodChannelModelBackend backendFor(
    String suffix,
    Future<dynamic> Function(MethodCall call)? handler,
  ) {
    final channelName = '$kAnimaRenderChannelPrefix$suffix';
    final channel = MethodChannel(channelName);
    channels.add(channel);
    calls.clear();
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      if (handler != null) return handler(call);
      if (call.method == 'load') {
        return <String, dynamic>{'handle': 'h-w231', 'textureId': 42};
      }
      return null;
    });
    return MethodChannelModelBackend(
      ModelKind.vrm,
      channelName,
      channel: channel,
    );
  }

  setUp(() {
    messenger = TestWidgetsFlutterBinding.instance.defaultBinaryMessenger;
  });

  tearDown(() {
    for (final channel in channels) {
      messenger.setMockMethodCallHandler(channel, null);
      channel.setMethodCallHandler(null);
    }
    channels.clear();
    calls.clear();
  });

  /// Sends one platform-initiated call into the backend's incoming handler
  /// and returns the reply envelope bytes the platform would receive.
  Future<ByteData?> platformCall(
    MethodChannelModelBackend backend,
    MethodCall call,
  ) {
    ByteData? reply;
    return messenger
        .handlePlatformMessage(
          backend.channelName,
          const StandardMethodCodec().encodeMethodCall(call),
          (data) => reply = data,
        )
        .then((_) async {
          // Stream delivery is asynchronous; let any event land first.
          await Future<void>.delayed(Duration.zero);
          return reply;
        });
  }

  group('platform-initiated calls that are not onLoadProgress', () {
    test('unknown method is answered as not-implemented (empty reply)', () async {
      final backend = backendFor('w231-unknown', null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      final reply = await platformCall(
        backend,
        const MethodCall('onSomethingElse', <String, dynamic>{
          'path': '/models/w231.vrm',
          'stage': 'texture',
        }),
      );

      // MethodChannel encodes a MissingPluginException from the incoming
      // handler as an empty (null) reply: the platform sees no handler.
      expect(reply, isNull);
      expect(events, isEmpty);
    });

    test('Dart-side methods from the platform are likewise rejected', () async {
      final backend = backendFor('w231-from-platform-load', null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      final reply = await platformCall(
        backend,
        const MethodCall('load', <String, dynamic>{'path': '/models/w231.vrm'}),
      );

      expect(reply, isNull);
      expect(events, isEmpty);
    });

    test('onLoadProgress still emits and replies null after a rejection', () async {
      final backend = backendFor('w231-reject-then-progress', null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      final rejected = await platformCall(
        backend,
        const MethodCall('bogus'),
      );
      expect(rejected, isNull);
      expect(events, isEmpty);

      final reply = await platformCall(
        backend,
        const MethodCall('onLoadProgress', <String, dynamic>{
          'path': '/models/w231.vrm',
          'stage': 'loaded',
          'detail': 'done',
        }),
      );

      // A handled call replies with a success envelope carrying null.
      expect(reply, isNotNull);
      expect(
        const StandardMethodCodec().decodeEnvelope(reply!),
        isNull,
      );
      expect(events, hasLength(1));
      expect(events.single.path, '/models/w231.vrm');
      expect(events.single.stage, 'loaded');
      expect(events.single.detail, 'done');
    });

    test('onLoadProgress with a non-String detail falls back to empty', () async {
      final backend = backendFor('w231-progress-bad-detail', null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      await platformCall(
        backend,
        const MethodCall('onLoadProgress', <String, dynamic>{
          'path': '/models/w231.vrm',
          'stage': 'begin',
          'detail': 512,
        }),
      );

      expect(events, hasLength(1));
      expect(events.single.stage, 'begin');
      expect(events.single.detail, '');
    });

    test('onLoadProgress missing path or stage emits nothing', () async {
      final backend = backendFor('w231-progress-malformed', null);
      final events = <ModelLoadProgress>[];
      final sub = backend.loadProgress.listen(events.add);
      addTearDown(sub.cancel);

      await platformCall(
        backend,
        const MethodCall('onLoadProgress', <String, dynamic>{
          'stage': 'texture',
        }),
      );
      await platformCall(
        backend,
        const MethodCall('onLoadProgress', <String, dynamic>{
          'path': '/models/w231.vrm',
        }),
      );
      await platformCall(
        backend,
        const MethodCall('onLoadProgress', 'not-a-map'),
      );

      expect(events, isEmpty);
    });
  });

  group('setOptions swallows not-implemented / unimplemented codes', () {
    const handle = NativeModelHandle('h-w231', textureId: 42);

    for (final code in <String>['not-implemented', 'unimplemented']) {
      test('PlatformException($code) completes without throwing', () async {
        final backend = backendFor('w231-setoptions-$code', (call) async {
          throw PlatformException(code: code, message: 'no live options');
        });

        await expectLater(
          backend.setOptions(handle, <String, dynamic>{'maxFps': 30}),
          completes,
        );
        expect(calls.single.method, 'setOptions');
        expect(
          (calls.single.arguments as Map<dynamic, dynamic>)['handle'],
          'h-w231',
        );
      });
    }

    test('other PlatformException codes still throw ModelBackendException', () async {
      final backend = backendFor('w231-setoptions-boom', (call) async {
        throw PlatformException(code: 'native-boom', message: 'boom');
      });

      await expectLater(
        backend.setOptions(handle, <String, dynamic>{'maxFps': 30}),
        throwsA(
          isA<ModelBackendException>().having(
            (e) => e.code,
            'code',
            'native-boom',
          ),
        ),
      );
    });

    test('empty PlatformException code maps to native-error', () async {
      final backend = backendFor('w231-setoptions-empty-code', (call) async {
        throw PlatformException(code: '', message: 'mystery failure');
      });

      await expectLater(
        backend.setOptions(handle, <String, dynamic>{'renderScale': 2.0}),
        throwsA(
          isA<ModelBackendException>().having(
            (e) => e.code,
            'code',
            'native-error',
          ),
        ),
      );
    });

    test('MissingPluginException on setOptions is also swallowed', () async {
      final backend = backendFor('w231-setoptions-missing', (call) async {
        throw MissingPluginException('no plugin');
      });

      await expectLater(
        backend.setOptions(handle, <String, dynamic>{'maxFps': 24}),
        completes,
      );
    });
  });

  group('load with null / empty options', () {
    test('null options sends only path and source to the platform', () async {
      final backend = backendFor('w231-load-null-options', null);

      final handle = await backend.load(asset, options: null);

      expect(handle.id, 'h-w231');
      expect(handle.textureId, 42);
      expect(calls.single.method, 'load');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.keys.toSet(), <String>{'path', 'source'});
      expect(args['path'], '/models/w231.vrm');
      expect(args['source'], 'file');
    });

    test('empty options map is treated like null options', () async {
      final backend = backendFor('w231-load-empty-options', null);

      final handle = await backend.load(
        asset,
        options: <String, dynamic>{},
      );

      expect(handle.id, 'h-w231');
      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.keys.toSet(), <String>{'path', 'source'});
      expect(args.containsKey('optionsJson'), isFalse);
      expect(args.containsKey('maxFps'), isFalse);
    });

    test('omitted options argument behaves like null', () async {
      final backend = backendFor('w231-load-omitted-options', null);

      await backend.load(asset);

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.keys.toSet(), <String>{'path', 'source'});
    });

    test('non-empty options without an fps key send no maxFps argument', () async {
      final backend = backendFor('w231-load-options-no-fps', null);

      await backend.load(
        asset,
        options: <String, dynamic>{'renderScale': 2.0},
      );

      final args = calls.single.arguments as Map<dynamic, dynamic>;
      expect(args.containsKey('optionsJson'), isTrue);
      expect(args.containsKey('maxFps'), isFalse);
    });
  });
}
