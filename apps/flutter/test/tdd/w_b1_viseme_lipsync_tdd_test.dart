// SPDX-License-Identifier: MIT
import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';

import 'package:anima_control/features/stage/method_channel_backend.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/model_runtime.dart';
import 'package:anima_control/features/stage/model_stage_runtime.dart';
import 'package:anima_control/speech/lip_sync_generator.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/viseme_analyzer.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

Int16List vowelPcm(int rate, double f1, double f2, {int ms = 50}) =>
    Int16List.fromList(
      List<int>.generate(
        rate * ms ~/ 1000,
        (i) =>
            (10000 *
                    (math.sin(2 * math.pi * f1 * i / rate) +
                        math.sin(2 * math.pi * f2 * i / rate)))
                .round(),
      ),
    );

MemoryPcmSource vowelSource({int channels = 1}) {
  final pcm = vowelPcm(16000, 300, 2500, ms: 100);
  return MemoryPcmSource(
    sampleRate: 16000,
    channels: channels,
    samples: [
      for (final sample in pcm)
        for (var c = 0; c < channels; c++) sample / 32768,
    ],
  );
}

class _Engine extends TtsEngine {
  @override
  String get id => 'test';
  @override
  int get sampleRate => 16000;
  @override
  Future<Float32List> synthesize(String text) async => Float32List.fromList(
    vowelPcm(16000, 500, 800).map((s) => s / 32768).toList(),
  );
  @override
  void dispose() {}
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();

  test(
    'spectral formants distinguish all five vowels at source sample rate',
    () {
      const formants = {
        'A': [800.0, 1200.0],
        'E': [500.0, 2000.0],
        'I': [300.0, 2500.0],
        'O': [500.0, 800.0],
        'U': [300.0, 700.0],
      };
      for (final rate in [8000, 16000, 44100]) {
        final analyzer = SpectralVisemeAnalyzer(sampleRate: rate);
        for (final entry in formants.entries) {
          final result = analyzer.analyzePcm16(
            vowelPcm(rate, entry.value[0], entry.value[1]),
          );
          final winner = result.rawWeights.entries
              .reduce((a, b) => a.value > b.value ? a : b)
              .key;
          expect(winner, entry.key, reason: '$rate Hz ${entry.key}');
          expect(result.volume, greaterThan(0.2));
        }
        expect(
          analyzer.analyzePcm16(Int16List(800)).rawWeights.values,
          everyElement(0),
        );
      }
      final sibilant = SpectralVisemeAnalyzer(sampleRate: 16000)
          .analyzePcm16(vowelPcm(16000, 5000, 6000));
      expect(sibilant.rawWeights['S'], greaterThan(0.9));
    },
  );

  test(
    'unobservable formant pairs never normalize spectral tails into vowels',
    () {
      final frame = SpectralVisemeAnalyzer(sampleRate: 1000)
          .analyzePcm16(vowelPcm(1000, 200, 400));
      expect(frame.rawWeights.values, everyElement(0.0));
      expect(frame.volume, greaterThan(0));
    },
  );

  test(
    'S projects to I by max, strict ties keep A/E, and output caps are exact',
    () {
      final driver = VisemeDriver();
      var result = driver.update(
        rawWeights: {'I': 0.3, 'S': 0.8},
        volume: 1,
        nowMs: 0,
        dtSeconds: 1,
      );
      final amp = math.pow(0.9, 0.7).toDouble();
      expect(result.ih, closeTo(0.7 * 0.7, 1e-9));
      driver.reset();
      result = driver.update(
        rawWeights: {'I': 0.2, 'S': 0.3},
        volume: 1,
        nowMs: 0,
        dtSeconds: 1,
      );
      expect(result.ih, closeTo(0.3 * amp * 0.7, 1e-9));
      driver.reset();
      result = driver.update(
        rawWeights: {'A': 1, 'E': 1, 'I': 1, 'O': 1, 'U': 1},
        volume: 2,
        nowMs: 0,
        dtSeconds: 1,
      );
      expect(result.aa, closeTo(0.49, 1e-12));
      expect(result.ee, closeTo(0.245, 1e-12));
      expect([result.ih, result.ou, result.oh], everyElement(0));
    },
  );

  test('attack 50/s release 30/s and silence cannot refresh last activity', () {
    final driver = VisemeDriver();
    final first = driver.update(
      rawWeights: {'A': 1},
      volume: 2,
      nowMs: 10,
      dtSeconds: 0.02,
    );
    expect(first.aa, closeTo(0.49 * (1 - math.exp(-1)), 1e-12));
    final release = driver.update(
      rawWeights: {'A': 1},
      volume: 0,
      nowMs: 30,
      dtSeconds: 0.02,
    );
    expect(release.aa, closeTo(first.aa * math.exp(-0.6), 1e-12));
    expect(driver.lastActiveMs, 10);
    final idle = driver.update(
      rawWeights: {},
      volume: 2,
      nowMs: 171,
      dtSeconds: 0.2,
    );
    expect(idle.maxWeight, 0);
    expect(driver.lastActiveMs, 10);
    driver.reset();
    expect(driver.lastActiveMs, 0);
    expect(
      driver
          .update(rawWeights: {}, volume: 0, nowMs: 0, dtSeconds: 1)
          .maxWeight,
      0,
    );
  });

  test('weights sanitize nonfinite values and preserve their JSON shape', () {
    final weights = VisemeWeights(
      aa: double.nan,
      ih: double.infinity,
      ou: -1,
      ee: 3,
      oh: 0.2,
    );
    expect(weights.toJson(), {
      'aa': 0.0,
      'ih': 0.0,
      'ou': 0.0,
      'ee': 1.0,
      'oh': 0.2,
    });
    expect(VisemeWeights.fromJson(weights.toJson()).toJson(), weights.toJson());
    expect(VisemeWeights.fromJson({}).maxWeight, 0);
    expect(VisemeWeights.zero.maxWeight, 0);
  });

  test('legacy scalar backend default projects max viseme weight', () async {
    final backend = _ScalarBackend();
    await backend.setVisemes(
      const NativeModelHandle('h'),
      VisemeWeights(aa: 0.1, ih: 0.4, ou: 0.2, ee: 0.3, oh: 0.25),
    );
    expect(backend.weights, [0.4]);
    const unavailable = UnavailableModelBackend(
      ModelKind.vrm,
      ModelRuntimeBlocker.missingRuntime,
    );
    await unavailable.setVisemes(
      const NativeModelHandle('h'),
      VisemeWeights(aa: 0.4),
    );
    await expectLater(
      unavailable.load(
        const ResolvedModelAsset(
          path: '/unavailable.vrm',
          source: 'file',
          byteLength: 0,
          originalValue: '/unavailable.vrm',
          fingerprint: 'test',
        ),
      ),
      throwsA(
        isA<ModelBackendException>().having(
          (e) => e.code,
          'code',
          'runtime-unavailable',
        ),
      ),
    );
  });

  test(
    'generator measures actual stereo PCM once and ends with a viseme reset',
    () async {
      final generator = LipSyncGenerator(
        actorId: 'actor',
        source: vowelSource(channels: 2),
        abort: AbortHandle(),
        seqOffset: 9,
        now: () => DateTime.fromMillisecondsSinceEpoch(50),
      );
      final frames = await generator.frames().toList();
      expect(frames, hasLength(3));
      expect(frames.first.visemes!.ih, greaterThan(frames.first.visemes!.aa));
      expect(frames.first.level, closeTo(10000 / 32768, 0.001));
      expect(frames.map((f) => f.seq), [9, 10, 11]);
      expect(frames.last.level, 0);
      expect(frames.last.visemes!.maxWeight, 0);
      expect(generator.nextSeq, 12);
    },
  );

  test('controller completion and stop close all vowels without replaying stale PCM', () async {
    final controller = LipSyncController(actorId: 'actor', engine: _Engine());
    final received = <LipSyncRmsData>[];
    final sub = controller.frames.listen(received.add);
    await controller.feed(vowelSource());
    await pumpEventQueue();
    expect(received.first.visemes!.ih, greaterThan(0));
    expect(received.last.visemes!.maxWeight, 0);
    final source = StreamController<double>();
    final feed = controller.feed(_StreamSource(source.stream));
    for (final s in vowelPcm(16000, 500, 800)) {
      source.add(s / 32768);
    }
    await pumpEventQueue();
    expect(received.last.visemes!.oh, greaterThan(0));
    controller.stop();
    await pumpEventQueue();
    expect(received.last.level, 0);
    expect(received.last.visemes!.maxWeight, 0);
    final count = received.length;
    await source.close();
    await feed;
    await pumpEventQueue();
    expect(received, hasLength(count));
    expect(received.map((f) => f.seq).toSet(), hasLength(received.length));
    await sub.cancel();
    controller.dispose();
  });

  test('runtime sends five weights unchanged, retains scalar routing and actor/seq gates', () async {
    final temp = await Directory.systemTemp.createTemp('b1-stage-');
    final asset = File('${temp.path}/model.vrm')..writeAsBytesSync([1]);
    final backend = RecordingModelBackend(ModelKind.vrm);
    final runtime = ModelStageRuntime(
      resolver: ModelAssetResolver(cacheDirectory: temp),
      backends: ModelBackendRegistry({ModelKind.vrm: backend}),
    );
    try {
      await runtime.load(
        DisplayModel(
          kind: ModelKind.vrm,
          asset: ModelAssetRef(
            kind: ModelKind.vrm,
            source: 'file',
            value: asset.path,
          ),
        ),
      );
      final weights = VisemeWeights(
        aa: 0.1,
        ih: 0.4,
        ou: 0.2,
        ee: 0.3,
        oh: 0.25,
      );
      LipSyncRmsData frame(int seq, {String actor = 'actor'}) => LipSyncRmsData(
        actorId: actor,
        level: 0.9,
        seq: seq,
        tsMs: 1,
        visemes: weights,
      );
      await runtime.lipSync(frame(5), actorId: 'actor');
      await runtime.lipSync(frame(5), actorId: 'actor');
      await runtime.lipSync(frame(6, actor: 'foreign'), actorId: 'actor');
      expect(backend.visemeWeights.single.toJson(), weights.toJson());
      expect(backend.lipSyncWeights, isEmpty);
      expect(runtime.snapshot.lipSyncWeight, 0.4);
      await runtime.lipSync(
        const LipSyncRmsData(actorId: 'actor', level: 0.5, seq: 6, tsMs: 2),
      );
      expect(backend.lipSyncWeights.single, greaterThan(0));
    } finally {
      await runtime.dispose();
      await backend.progressController.close();
      await temp.delete(recursive: true);
    }
  });

  test('method channel sends five values and scalar fallback is only for unavailable method', () async {
    const channel = MethodChannel('test/b1-visemes');
    final calls = <MethodCall>[];
    Object? failure;
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, (call) async {
          calls.add(call);
          if (call.method == 'setVisemes' && failure != null) throw failure;
          return null;
        });
    final backend = MethodChannelModelBackend(
      ModelKind.vrm,
      channel.name,
      channel: channel,
    );
    final weights = VisemeWeights(aa: 0.1, ih: 0.4, ou: 0.2, ee: 0.3, oh: 0.25);
    const handle = NativeModelHandle('7');
    await backend.setVisemes(handle, weights);
    expect(calls.single.method, 'setVisemes');
    expect(calls.single.arguments, {'handle': '7', ...weights.toJson()});
    for (final error in [
      MissingPluginException(),
      PlatformException(code: 'unknown-method'),
      PlatformException(code: 'not-implemented'),
      PlatformException(code: 'unimplemented'),
    ]) {
      calls.clear();
      failure = error;
      await backend.setVisemes(handle, weights);
      expect(calls.map((c) => c.method), ['setVisemes', 'setLipSync']);
      expect(calls.last.arguments, {'handle': '7', 'weight': 0.4});
    }
    failure = PlatformException(code: 'bad-model');
    await expectLater(
      backend.setVisemes(handle, weights),
      throwsA(
        isA<ModelBackendException>().having((e) => e.code, 'code', 'bad-model'),
      ),
    );
    TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger
        .setMockMethodCallHandler(channel, null);
  });
}

class _ScalarBackend extends ModelBackend {
  final List<double> weights = <double>[];
  @override
  ModelKind get kind => ModelKind.vrm;
  @override
  Stream<ModelLoadProgress> get loadProgress =>
      const Stream<ModelLoadProgress>.empty();
  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async => const NativeModelHandle('h');
  @override
  Future<void> setLipSync(NativeModelHandle handle, double weight) async {
    weights.add(weight);
  }

  @override
  Future<void> setEmotion(
    NativeModelHandle handle,
    StageExpressionCue cue,
  ) async {}
  @override
  Future<void> setAmbientPhase(NativeModelHandle handle, double phase) async {}
  @override
  Future<void> dispose(NativeModelHandle handle) async {}
}

class _StreamSource implements PcmSource {
  _StreamSource(this.stream);
  final Stream<double> stream;
  @override
  int get sampleRate => 16000;
  @override
  int get channels => 1;
  @override
  Stream<double> open() => stream;
}
