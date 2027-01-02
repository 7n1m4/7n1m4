// SPDX-License-Identifier: MIT
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:flutter_anima_render/flutter_anima_render.dart';

/// Mock native side mirroring flutter_anima_render_plugin.cc:
/// parse_handle (string required, strtoull, id==0 rejected -> invalid-handle
/// "missing or malformed model handle"; unknown id -> invalid-handle
/// "unknown model handle"), arg_string default "", arg_int64 default 0,
/// arg_double default 0.0 (int coerced), load empty path ->
/// invalid-argument "load requires a path", failed load -> load-failed,
/// success -> {handle: String(id), textureId: int}, unknown post-load
/// method -> not-implemented "unknown method" (but handle is parsed first).
class Native {
  Native(this.channelName, this.known);
  final String channelName;
  final Set<int> known;
  final List<MethodCall> calls = <MethodCall>[];
  bool loadSucceeds = true;
  int nextTextureId = 7;
  Object? parseHandle(Object? args) {
    final v = (args as Map<Object?, Object?>?)?['handle'];
    if (v is! String) {
      throw PlatformException(
        code: 'invalid-handle',
        message: 'missing or malformed model handle',
      );
    }
    // strtoull(text, &end, 10): rejects if no digits consumed or id==0.
    final m = RegExp(r'^\s*[+-]?(\d+)').firstMatch(v);
    if (m == null) {
      throw PlatformException(
        code: 'invalid-handle',
        message: 'missing or malformed model handle',
      );
    }
    final id = int.parse(m.group(1)!);
    if (id == 0) {
      throw PlatformException(
        code: 'invalid-handle',
        message: 'missing or malformed model handle',
      );
    }
    if (!known.contains(id)) {
      throw PlatformException(
        code: 'invalid-handle',
        message: 'unknown model handle',
      );
    }
    return id;
  }

  static String argString(Map a, String k) =>
      a[k] is String ? a[k] as String : '';
  static int argInt(Map a, String k) => a[k] is int
      ? a[k] as int
      : (a[k] is double ? (a[k] as double).toInt() : 0);
  static double argDouble(Map a, String k) {
    final v = a[k];
    if (v is int) return v.toDouble();
    if (v is double) return v;
    return 0.0;
  }

  Future<Object?> handle(MethodCall call) async {
    calls.add(call);
    final a =
        (call.arguments as Map<Object?, Object?>?)?.cast<String, Object?>() ??
        <String, Object?>{};
    switch (call.method) {
      case 'isAvailable':
        return true;
      case 'load':
        if (argString(a, 'path').isEmpty) {
          throw PlatformException(
            code: 'invalid-argument',
            message: 'load requires a path',
          );
        }
        if (!loadSucceeds) {
          throw PlatformException(
            code: 'load-failed',
            message: 'airi_render_load failed',
          );
        }
        final id = known.isEmpty ? 42 : known.first;
        return <String, Object?>{'handle': '$id', 'textureId': nextTextureId};
      case 'dispose':
        final id = parseHandle(a);
        known.remove(id);
        return null;
      case 'setLipSync':
        parseHandle(a);
        captured['weight'] = argDouble(a, 'weight');
        return null;
      case 'setEmotion':
        parseHandle(a);
        captured['tag'] = argString(a, 'tag');
        captured['kind'] = argString(a, 'kind');
        captured['intensity'] = argDouble(a, 'intensity');
        captured['seq'] = argInt(a, 'seq');
        captured['tsMs'] = argInt(a, 'tsMs');
        return null;
      case 'setOptions':
        parseHandle(a);
        captured['maxFps'] = a.containsKey('maxFps')
            ? argInt(a, 'maxFps').clamp(0, 120)
            : null;
        captured['optionsJson'] = argString(a, 'optionsJson');
        return null;
      default:
        parseHandle(a);
        throw PlatformException(
          code: 'not-implemented',
          message: 'unknown method',
        );
    }
  }

  final Map<String, Object?> captured = <String, Object?>{};
  Map<String, Object?> get cap => captured;
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  late Native native;
  late MethodChannel channel;

  setUp(() {
    native = Native('org.moeru.airi/anima/model/vrm', <int>{42});
    channel = MethodChannel(native.channelName);
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, native.handle);
  });
  tearDown(() {
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
  });

  Future<PlatformException> err(Future<Object?> f) async {
    try {
      await f;
    } on PlatformException catch (e) {
      return e;
    }
    fail('expected PlatformException');
  }

  test('the registered VRM channel reaches native', () async {
    for (final kind in ['vrm']) {
      final name = '$kAnimaRenderChannelPrefix$kind';
      final ch = MethodChannel(name);
      final seen = <String>[];
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(ch, (c) async {
            seen.add(c.method);
            return c.method == 'isAvailable' ? true : null;
          });
      expect(await ch.invokeMethod<bool>('isAvailable'), isTrue);
      expect(name, 'org.moeru.airi/anima/model/$kind');
      expect(seen, ['isAvailable']);
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
          .setMockMethodCallHandler(ch, null);
    }
  });

  test(
    'load success: string handle and textureId round-trip exactly',
    () async {
      final r = await channel.invokeMapMethod<String, Object>('load', {
        'path': '/m.vrm',
        'source': '/root',
        'maxFps': 60,
      });
      expect(r, {'handle': '42', 'textureId': 7});
      expect(r!['handle'], isA<String>());
      expect(int.parse(r['handle']! as String), 42);
      expect(native.calls.single.method, 'load');
      expect((native.calls.single.arguments as Map)['maxFps'], 60);
    },
  );

  test('load empty/missing path -> invalid-argument, exact message', () async {
    for (final args in [
      {'path': ''},
      <String, Object?>{},
      {'path': 3},
    ]) {
      final e = await err(channel.invokeMethod('load', args));
      expect(e.code, 'invalid-argument');
      expect(e.message, 'load requires a path');
    }
  });

  test('failed load -> load-failed; sentinel texture is 4294967295', () async {
    native.loadSucceeds = false;
    final e = await err(channel.invokeMethod('load', {'path': '/x'}));
    expect(e.code, 'load-failed');
    expect(kAnimaRenderNoTexture, 4294967295);
    native.loadSucceeds = true;
    native.nextTextureId = kAnimaRenderNoTexture;
    final r = await channel.invokeMapMethod<String, Object>('load', {
      'path': '/x',
    });
    expect(r!['textureId'], kAnimaRenderNoTexture);
  });

  test('malformed handles -> invalid-handle/missing or malformed (incl. 0, empty, non-string)', () async {
    for (final args in [
      <String, Object?>{},
      {'handle': ''},
      {'handle': '0'},
      {'handle': 'abc'},
      {'handle': 42},
      {'handle': true},
    ]) {
      final e = await err(channel.invokeMethod('dispose', args));
      expect(e.code, 'invalid-handle', reason: '$args');
      expect(e.message, 'missing or malformed model handle', reason: '$args');
    }
    expect(native.known, {42}); // nothing disposed
  });

  test(
    'well-formed but unknown handle -> invalid-handle/unknown model handle',
    () async {
      final e = await err(channel.invokeMethod('dispose', {'handle': '999'}));
      expect(e.code, 'invalid-handle');
      expect(e.message, 'unknown model handle');
    },
  );

  test('missing optional args default: strings "", int64 0, double 0.0, int->double coercion; maxFps clamped 0..120', () async {
    await channel.invokeMethod('setEmotion', {'handle': '42'});
    expect(native.cap, {
      'tag': '',
      'kind': '',
      'intensity': 0.0,
      'seq': 0,
      'tsMs': 0,
    });
    await channel.invokeMethod('setLipSync', {'handle': '42', 'weight': 1});
    expect(native.cap['weight'], 1.0);
    expect(native.cap['weight'], isA<double>());
    await channel.invokeMethod('setOptions', {'handle': '42', 'maxFps': 999});
    expect(native.cap['maxFps'], 120);
    await channel.invokeMethod('setOptions', {'handle': '42'});
    expect(
      native.cap['maxFps'],
      isNull,
    ); // .cc only touches max_fps when key present
    expect(native.cap['optionsJson'], '');
  });

  test('dispose sequence: succeeds once, erases model; second dispose is unknown-handle; method order recorded', () async {
    await channel.invokeMethod('setLipSync', {'handle': '42', 'weight': 0.5});
    expect(await channel.invokeMethod('dispose', {'handle': '42'}), isNull);
    expect(native.known, isEmpty);
    final e = await err(channel.invokeMethod('dispose', {'handle': '42'}));
    expect(e.code, 'invalid-handle');
    expect(e.message, 'unknown model handle');
    expect(native.calls.map((c) => c.method), [
      'setLipSync',
      'dispose',
      'dispose',
    ]);
  });

  test('unknown method still parses handle first, then not-implemented/unknown method', () async {
    final bad = await err(channel.invokeMethod('bogus', {'handle': 'nope'}));
    expect(bad.code, 'invalid-handle');
    final e = await err(channel.invokeMethod('bogus', {'handle': '42'}));
    expect(e.code, 'not-implemented');
    expect(e.message, 'unknown method');
  });
}
