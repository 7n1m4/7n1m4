// SPDX-License-Identifier: MIT

import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  const kinds = <String>['vrm'];

  test('channel prefix is the exact frozen native prefix', () {
    expect(kAnimaRenderChannelPrefix, 'org.moeru.airi/anima/model/');
    expect(kAnimaRenderChannelPrefix.endsWith('/'), isTrue);
    expect(kAnimaRenderChannelPrefix.split('/'), <dynamic>[
      'org.moeru.airi',
      'anima',
      'model',
      '',
    ]);
  });

  test('no-texture sentinel is exactly UINT32_MAX', () {
    expect(kAnimaRenderNoTexture, 4294967295);
    expect(kAnimaRenderNoTexture, 0xFFFFFFFF);
    expect(kAnimaRenderNoTexture.bitLength, 32);
  });

  test('sentinel is distinct from plausible minted texture ids', () {
    for (final id in <int>[-1, 0, 1, 2, 42, 2147483647]) {
      expect(kAnimaRenderNoTexture, isNot(id), reason: 'id=$id');
    }
    // One below the sentinel is a valid (max-1) id, not the sentinel.
    expect(kAnimaRenderNoTexture - 1, 4294967294);
    expect(kAnimaRenderNoTexture - 1, isNot(kAnimaRenderNoTexture));
  });

  test('each kind forms its exact full channel name from the prefix', () {
    const expected = <String, String>{'vrm': 'org.moeru.airi/anima/model/vrm'};
    expected.forEach((kind, channel) {
      expect('$kAnimaRenderChannelPrefix$kind', channel);
    });
  });

  test('full channel names are pairwise distinct per kind', () {
    final channels = kinds.map((k) => '$kAnimaRenderChannelPrefix$k').toSet();
    expect(channels.length, kinds.length);
    expect(kAnimaRenderChannelPrefix, isNot(channels.first));
  });

  test('MethodChannel built from prefix+kind delivers exact load invocation '
      'and decodes a texture-id reply', () async {
    const channel = MethodChannel('${kAnimaRenderChannelPrefix}vrm');
    String? seenChannel;
    MethodCall? seenCall;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          seenChannel = channel.name;
          seenCall = call;
          return 7;
        });
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null),
    );

    final result = await channel.invokeMethod<int>('load', <String, Object?>{
      'path': '/models/avatar.vrm',
      'optionsJson': '{"quality":"high"}',
      'maxFps': 60,
    });

    expect(seenChannel, 'org.moeru.airi/anima/model/vrm');
    expect(seenCall!.method, 'load');
    expect(seenCall!.arguments, <String, Object?>{
      'path': '/models/avatar.vrm',
      'optionsJson': '{"quality":"high"}',
      'maxFps': 60,
    });
    expect(result, 7);
    expect(result, isNot(kAnimaRenderNoTexture));
  });

  test(
    'no-texture reply is decodable and equals the sentinel exactly',
    () async {
      const channel = MethodChannel('${kAnimaRenderChannelPrefix}vrm');
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
            expect(call.method, 'load');
            expect(call.arguments, <String, Object?>{'path': '/models/x.vrm'});
            return kAnimaRenderNoTexture;
          });
      addTearDown(
        () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(channel, null),
      );

      final result = await channel.invokeMethod<int>('load', <String, Object?>{
        'path': '/models/x.vrm',
      });
      expect(result, kAnimaRenderNoTexture);
      expect(result, 4294967295);
    },
  );

  test(
    'PlatformException from a kind channel propagates code/message intact',
    () async {
      const channel = MethodChannel('${kAnimaRenderChannelPrefix}vrm');
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, (call) async {
            throw PlatformException(
              code: 'load-failed',
              message: 'airi_render_load failed',
            );
          });
      addTearDown(
        () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
            .setMockMethodCallHandler(channel, null),
      );

      await expectLater(
        channel.invokeMethod<int>('load', <String, Object?>{
          'path': '/models/x.vrm',
        }),
        throwsA(
          isA<PlatformException>()
              .having((e) => e.code, 'code', 'load-failed')
              .having((e) => e.message, 'message', 'airi_render_load failed'),
        ),
      );
    },
  );

  test('isAvailable-style boolean reply decodes on the vrm channel', () async {
    const channel = MethodChannel('${kAnimaRenderChannelPrefix}vrm');
    MethodCall? seen;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          seen = call;
          return true;
        });
    addTearDown(
      () => TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(channel, null),
    );

    final available = await channel.invokeMethod<bool>('isAvailable');
    expect(seen!.method, 'isAvailable');
    expect(seen!.arguments, isNull);
    expect(available, isTrue);
  });
}
