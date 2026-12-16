// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/tachie_manifest.dart';
import 'package:anima_control/features/stage/tachie_sprite_stage.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';

final _pixel = MemoryImage(base64Decode(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a8X8AAAAASUVORK5CYII=',
));

Map<String, dynamic> _card(Object? descriptor, {List<Object?>? outfits}) => {
  'data': {
    'extensions': {
      'airi': {'tachie': descriptor, if (outfits != null) 'outfits': outfits},
    },
  },
};

Map<String, Object?> _descriptor() => {
  'baseSprite': 'base.png',
  'expressions': {'neutral': 'neutral.png', 'happy': 'happy.webp'},
  'mouthSprites': {'closed': 'closed.png', 'open': 'open.png'},
  'blinkSprite': 'blink.png',
  'outfitLayers': [
    {'id': 'coat', 'path': 'coat.png', 'zIndex': 4, 'defaultEnabled': true},
    {'id': 'hat', 'path': 'hat.png', 'zIndex': 8, 'defaultEnabled': false},
    {'id': 'back', 'path': 'back.png', 'zIndex': -1},
  ],
  'scale': 1.2,
  'offsetX': 8,
  'offsetY': -3,
};

StageExpressionCue _cue(String tag, int seq, {String kind = 'emotion', String actor = 'a'}) =>
    StageExpressionCue(tag: tag, kind: kind, intensity: .8, actorId: actor, seq: seq, tsMs: seq);

LipSyncRmsData _frame(double level, int seq, {String actor = 'a'}) =>
    LipSyncRmsData(actorId: actor, level: level, seq: seq, tsMs: seq);

Matcher _manifestError(String code) => isA<TachieManifestException>().having(
  (error) => error.code, 'code', code,
);

Future<void> _pumpSprite(
  WidgetTester tester, {
  TachieManifest? manifest,
  StageRenderState? render,
  Stream<LipSyncRmsData>? frames,
  Set<String>? active,
  double weight = 0,
  bool reducedMotion = false,
  bool mediaReduced = false,
  bool tickers = true,
  bool idle = false,
  String? actorId = 'a',
}) async {
  await tester.pumpWidget(MaterialApp(home: MediaQuery(
    data: MediaQueryData(disableAnimations: mediaReduced),
    child: TickerMode(enabled: tickers, child: SizedBox(
      width: 300,
      height: 400,
      child: TachieSpriteStage(
        manifest: manifest ?? TachieManifest.parse(_descriptor()),
        render: render,
        frames: frames,
        actorId: actorId,
        imageProviderFactory: (_) => _pixel,
        activeOutfitLayerIds: active,
        lipSyncWeight: weight,
        idleBreathing: idle,
        reducedMotion: reducedMotion,
      ),
    )),
  )));
  await tester.pump();
}

Finder _sprite(String path) => find.byKey(ValueKey('tachie-sprite:$path'));

class _LoopbackHttp extends HttpOverrides {}

class _ManifestBundle extends CachingAssetBundle {
  _ManifestBundle(this.bytes);
  final List<int>? bytes;

  @override
  Future<ByteData> load(String key) async {
    if (bytes == null) throw FlutterError('Missing asset');
    return ByteData.sublistView(Uint8List.fromList(bytes!));
  }
}

void main() {
  group('Tachie manifest', () {
    test('parses inline cards, all sprite channels, layers and placement', () {
      final model = DisplayModel.fromCard(_card(_descriptor(), outfits: [
        {'id': 'hat', 'defaultEnabled': true},
        {'id': 'coat', 'defaultEnabled': false},
      ]));
      expect(model.kind, ModelKind.tachie);
      expect(model.problem, isNull);
      expect(model.activeOutfitLayerIds, {'hat'});
      final manifest = model.tachieManifest!;
      expect(manifest.baseSprite, 'base.png');
      expect(manifest.expressions, {'neutral': 'neutral.png', 'happy': 'happy.webp'});
      expect(manifest.mouthSprites, {'closed': 'closed.png', 'open': 'open.png'});
      expect(manifest.blinkSprite, 'blink.png');
      expect(manifest.outfitLayers.map((layer) => layer.id), ['back', 'coat', 'hat']);
      expect(manifest.outfitLayers[1].defaultEnabled, isTrue);
      expect(manifest.scale, 1.2);
      expect(manifest.offsetX, 8);
      expect(manifest.offsetY, -3);
    });

    test('accepts direct local, URL and Flutter asset images', () {
      for (final path in [
        '/models/portrait.PNG', 'https://example.test/a.webp?v=1',
        'file:///tmp/a.jpg', 'asset:portraits/a.jpeg', 'assets/a.png',
      ]) {
        expect(TachieManifest.parse(path).baseSprite, path);
        expect(DisplayModel.fromCard(_card(path)).tachieManifest!.baseSprite, path);
        expect(TachieManifest.parse({'file': path}).baseSprite, path);
        expect(TachieManifest.parse({'url': path}).baseSprite, path);
      }
      final bare = DisplayModel.fromCard({
        'extensions': {'airi': {'tachie': {'baseSprite': 'portrait.png'}}},
      });
      expect(bare.kind, ModelKind.tachie);
    });

    test('resolves relative sprites against JSON manifest origin', () {
      final manifest = TachieManifest.parse(jsonEncode(_descriptor()),
        baseUri: Uri.parse('https://cdn.test/characters/alice/manifest.json'));
      expect(manifest.baseSprite, 'https://cdn.test/characters/alice/base.png');
      expect(manifest.expressions['happy'], 'https://cdn.test/characters/alice/happy.webp');
      expect(manifest.mouthSprites['open'], 'https://cdn.test/characters/alice/open.png');
      expect(manifest.blinkSprite, 'https://cdn.test/characters/alice/blink.png');
      expect(manifest.outfitLayers.first.path, 'https://cdn.test/characters/alice/back.png');
      expect(TachieManifest.parse({'baseSprite': '/shared/a.png'},
        baseUri: Uri.parse('file:///models/m.json')).baseSprite, 'file:///shared/a.png');
      expect(TachieManifest.parse({'baseSprite': 'https://other.test/a.png'},
        baseUri: Uri.parse('https://cdn.test/m.json')).baseSprite, 'https://other.test/a.png');
    });

    test('supports visemes and ordered map layers without inventing art', () {
      final manifest = TachieManifest.parse({
        'baseSprite': 'a.png',
        'mouthSprites': {for (final key in ['aa', 'ih', 'ou', 'ee', 'oh']) key: '$key.png'},
        'outfitLayers': {
          'coat': {'path': 'coat.png', 'defaultEnabled': true},
          'hat': {'path': 'hat.png'},
        },
      });
      expect(manifest.mouthSprites.keys, ['aa', 'ih', 'ou', 'ee', 'oh']);
      expect(manifest.outfitLayers.map((layer) => layer.id), ['coat', 'hat']);
      expect(manifest.scale, 1);
      expect(manifest.offsetX, 0);
      expect(manifest.offsetY, 0);
      expect(manifest.blinkSprite, isNull);
      expect(() => manifest.expressions['sad'] = 'sad.png', throwsUnsupportedError);
    });

    test('reports missing art and malformed descriptors as typed failures', () {
      for (final descriptor in [null, 7, [], {}, '', {'expressions': {'happy': 'h.png'}}, {'baseSprite': ''}]) {
        expect(() => TachieManifest.parse(descriptor), throwsA(_manifestError('missing-sprite')));
      }
      for (final descriptor in [
        'portrait.json', 'ftp://example.test/a.png', {'baseSprite': 'a.vrm'},
        {'baseSprite': 4}, {'baseSprite': 'a.png', 'expressions': []},
        {'baseSprite': 'a.png', 'expressions': {'sad': 4}},
        {'baseSprite': 'a.png', 'expressions': {'': 'a.png'}},
        {'baseSprite': 'a.png', 'expressions': {1: 'a.png'}},
        {'baseSprite': 'a.png', 'mouthSprites': {'open': 'not-an-image'}},
        {'baseSprite': 'a.png', 'blinkSprite': 5},
        {'baseSprite': 'a.png', 'outfitLayers': false},
        {'baseSprite': 'a.png', 'outfitLayers': [5]},
        {'baseSprite': 'a.png', 'outfitLayers': [{'path': 'coat.png'}]},
        {'baseSprite': 'a.png', 'outfitLayers': [{'id': 'coat', 'path': 'coat.png', 'zIndex': 1.5}]},
        {'baseSprite': 'a.png', 'outfitLayers': [{'id': 'coat', 'path': 'coat.png', 'defaultEnabled': 5}]},
        {'baseSprite': 'a.png', 'outfitLayers': [{'id': 'coat', 'path': 'coat.png'}, {'id': 'coat', 'path': 'c.png'}]},
        {'baseSprite': 'a.png', 'scale': 0}, {'baseSprite': 'a.png', 'scale': 'bad'},
        {'baseSprite': 'a.png', 'offsetY': double.infinity},
        {'baseSprite': 'a.png', 'offsetX': double.nan},
      ]) {
        expect(() => TachieManifest.parse(descriptor), throwsA(_manifestError('invalid-sprite')));
      }
      expect(() => TachieManifest.parse('{broken'), throwsA(_manifestError('invalid-manifest')));
      expect(() => TachieManifest.parse({}), throwsA(predicate<Object>(
        (error) => error.toString().contains('baseSprite'),
      )));
    });

    test('wire aliases and JSON file descriptors retain Tachie routing', () {
      for (final name in ['tachie', 'tachie-json', 'tachie-image', 'sprite-2d']) {
        expect(ModelKind.fromWireName(name), ModelKind.tachie);
      }
      expect(ModelKind.tachie.wireName, 'tachie');
      final model = DisplayModel.fromCard(_card({'source': 'file', 'file': '/models/m.json'}));
      expect(model.kind, ModelKind.tachie);
      expect(model.asset!.value, '/models/m.json');
      expect(model.tachieManifest, isNull);
      expect(model.problem, isNull);
    });

    test('local manifest names and inline portraits keep their intended source', () {
      final local = DisplayModel.fromCard(_card('http-costume.json'));
      expect(local.asset!.source, 'file');
      expect(local.problem, isNull);
      final inline = DisplayModel.fromCard(_card({'baseSprite': 'portrait.png', 'file': 'metadata.json'}));
      expect(inline.tachieManifest!.baseSprite, 'portrait.png');
      expect(inline.asset, isNull);
    });
  });

  testWidgets('emotion crossfades while motion and VFX stay non-facial', (tester) async {
    final render = StageRenderState(actorId: 'a');
    addTearDown(render.dispose);
    await _pumpSprite(tester, render: render);
    expect(_sprite('neutral.png'), findsOneWidget);
    render.applyCue(_cue('happy', 1));
    await tester.pump();
    expect(_sprite('happy.webp'), findsOneWidget);
    expect(tester.widget<AnimatedSwitcher>(find.byType(AnimatedSwitcher)).duration, isNot(Duration.zero));
    await tester.pump(const Duration(milliseconds: 200));
    expect(_sprite('neutral.png'), findsNothing);
    render.applyCue(_cue('nod', 2, kind: 'motion'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    final moved = tester.widget<Transform>(find.byKey(const ValueKey('tachie-placement'))).transform;
    expect(moved.storage[13], isNot(-3));
    expect(_sprite('happy.webp'), findsOneWidget);
    render.applyCue(_cue('sparkle', 3, kind: 'vfx'));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 100));
    expect(tester.widget<Image>(_sprite('happy.webp')).color, isNotNull);
    await tester.pump(const Duration(seconds: 1));
    expect(tester.widget<Image>(_sprite('happy.webp')).color, isNull);
    render.applyCue(_cue('unmapped', 4));
    await tester.pump();
    expect(_sprite('neutral.png'), findsOneWidget);
    render.clearTransient();
    await tester.pump();
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump(const Duration(seconds: 10));
    expect(tester.takeException(), isNull);
  });

  testWidgets('reduced motion cancels an expression crossfade already in flight', (tester) async {
    final render = StageRenderState(actorId: 'a');
    addTearDown(render.dispose);
    await _pumpSprite(tester, render: render);
    render.applyCue(_cue('happy', 1));
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 30));
    await _pumpSprite(tester, render: render, mediaReduced: true);
    expect(tester.hasRunningAnimations, isFalse);
    expect(_sprite('neutral.png'), findsNothing);
    expect(_sprite('happy.webp'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('stream RMS switches mouth and rejects stale or foreign frames', (tester) async {
    final frames = StreamController<LipSyncRmsData>.broadcast(sync: true);
    addTearDown(frames.close);
    await _pumpSprite(tester, frames: frames.stream, mediaReduced: true);
    expect(_sprite('closed.png'), findsOneWidget);
    frames.add(_frame(.1, 1));
    await tester.pump();
    expect(_sprite('open.png'), findsOneWidget);
    frames.add(_frame(0, 1));
    frames.add(_frame(0, 2, actor: 'other'));
    await tester.pump();
    expect(_sprite('open.png'), findsOneWidget);
    frames.add(_frame(0, 3));
    await tester.pump();
    expect(_sprite('closed.png'), findsOneWidget);
    expect(_sprite('open.png'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(frames.hasListener, isFalse);
  });

  testWidgets('render-state RMS, direct weight and viseme-only mouths reset', (tester) async {
    final render = StageRenderState(actorId: 'a');
    addTearDown(render.dispose);
    final manifest = TachieManifest.parse({'baseSprite': 'base.jpg', 'mouthSprites': {'aa': 'aa.png'}});
    await _pumpSprite(tester, manifest: manifest, render: render, reducedMotion: true);
    render.applyFrame(_frame(.8, 1));
    await tester.pump();
    expect(_sprite('aa.png'), findsOneWidget);
    render.applyFrame(_frame(0, 2));
    await tester.pump();
    expect(_sprite('aa.png'), findsNothing);
    render.clearTransient();
    await tester.pump();
    await _pumpSprite(tester, manifest: manifest, weight: .8, reducedMotion: true);
    expect(_sprite('aa.png'), findsOneWidget);
    await _pumpSprite(tester, manifest: manifest, weight: 0, reducedMotion: true);
    expect(_sprite('aa.png'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('outfit IDs override defaults immediately and preserve layer order', (tester) async {
    await _pumpSprite(tester, mediaReduced: true);
    expect(_sprite('coat.png'), findsOneWidget);
    expect(_sprite('hat.png'), findsNothing);
    await _pumpSprite(tester, mediaReduced: true, active: {'back', 'hat'});
    expect(_sprite('coat.png'), findsNothing);
    expect(_sprite('hat.png'), findsOneWidget);
    final paths = tester.widgetList<Image>(find.byType(Image)).map((image) => image.key).toList();
    expect(paths.indexOf(const ValueKey('tachie-sprite:back.png')),
      lessThan(paths.indexOf(const ValueKey('tachie-sprite:neutral.png'))));
    await _pumpSprite(tester, mediaReduced: true, active: {});
    expect(_sprite('hat.png'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('idle breathing and blink stop for reduced motion, pause and dispose', (tester) async {
    final render = StageRenderState(actorId: 'a');
    addTearDown(render.dispose);
    await _pumpSprite(tester, render: render, idle: true);
    await tester.pump(const Duration(seconds: 4));
    expect(_sprite('blink.png'), findsOneWidget);
    await tester.pump(const Duration(milliseconds: 150));
    expect(_sprite('blink.png'), findsNothing);
    expect(tester.hasRunningAnimations, isTrue);
    await _pumpSprite(tester, render: render, idle: true, mediaReduced: true);
    expect(tester.hasRunningAnimations, isFalse);
    render.applyCue(_cue('tilt', 1, kind: 'motion'));
    render.applyCue(_cue('aura', 2, kind: 'vfx'));
    await tester.pump(const Duration(seconds: 4));
    expect(_sprite('blink.png'), findsNothing);
    expect(tester.widget<AnimatedSwitcher>(find.byType(AnimatedSwitcher)).duration, Duration.zero);
    await _pumpSprite(tester, render: render, idle: true, reducedMotion: true);
    expect(tester.hasRunningAnimations, isFalse);
    await _pumpSprite(tester, render: render, idle: true);
    render.setPaused(true);
    await tester.pump();
    expect(tester.hasRunningAnimations, isFalse);
    render.setPaused(false);
    await tester.pump();
    await _pumpSprite(tester, render: render, idle: true, tickers: false);
    expect(tester.hasRunningAnimations, isFalse);
    await _pumpSprite(tester, render: render, idle: true);
    await tester.pump(const Duration(seconds: 4));
    expect(_sprite('blink.png'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pump(const Duration(seconds: 20));
    expect(tester.hasRunningAnimations, isFalse);
    expect(tester.takeException(), isNull);
  });

  testWidgets('state, streams, actor and manifest can be replaced without stale animation', (tester) async {
    final first = StageRenderState(actorId: 'a');
    final second = StageRenderState(actorId: 'b');
    final oldFrames = StreamController<LipSyncRmsData>.broadcast(sync: true);
    final newFrames = StreamController<LipSyncRmsData>.broadcast(sync: true);
    addTearDown(first.dispose);
    addTearDown(second.dispose);
    addTearDown(oldFrames.close);
    addTearDown(newFrames.close);
    await _pumpSprite(tester, render: first, frames: oldFrames.stream, mediaReduced: true);
    oldFrames.add(_frame(.9, 1));
    await tester.pump();
    expect(_sprite('open.png'), findsOneWidget);
    await _pumpSprite(tester, render: second, frames: newFrames.stream, actorId: 'b', mediaReduced: true);
    expect(oldFrames.hasListener, isFalse);
    first.applyCue(_cue('happy', 1));
    newFrames.add(_frame(.8, 1, actor: 'b'));
    await tester.pump();
    expect(_sprite('open.png'), findsOneWidget);
    expect(_sprite('happy.webp'), findsNothing);
    second.applyCue(_cue('happy', 1, actor: 'b'));
    await tester.pump();
    expect(_sprite('happy.webp'), findsOneWidget);
    await _pumpSprite(tester, manifest: TachieManifest.parse('plain.png'), weight: .8, mediaReduced: true);
    expect(_sprite('plain.png'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(newFrames.hasListener, isFalse);
  });

  test('loads local, bundled and remote JSON with typed IO failures', () async {
    final directory = Directory.systemTemp.createTempSync('tachie-load-');
    addTearDown(() => directory.deleteSync(recursive: true));
    final file = File('${directory.path}/manifest.json')..writeAsStringSync('{"baseSprite":"a.png"}');
    expect((await loadTachieManifest(file.uri.toString())).baseSprite, file.uri.resolve('a.png').toString());
    expect((await loadTachieManifest('asset:portraits/manifest.json',
      assetBundle: _ManifestBundle(utf8.encode('{"baseSprite":"a.png"}')))).baseSprite, 'asset:portraits/a.png');
    await expectLater(loadTachieManifest('asset:missing.json', assetBundle: _ManifestBundle(null)),
      throwsA(_manifestError('manifest-load-failed')));
    await expectLater(loadTachieManifest('${directory.path}/missing.json'),
      throwsA(_manifestError('manifest-load-failed')));
    file.writeAsBytesSync([0xff]);
    await expectLater(loadTachieManifest(file.path), throwsA(_manifestError('invalid-manifest')));
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    addTearDown(() => server.close(force: true));
    final serving = server.listen((request) async {
      request.response.statusCode = request.uri.path == '/missing.json' ? 404 : 200;
      request.response.write('{"baseSprite":"portrait.webp"}');
      await request.response.close();
    });
    addTearDown(serving.cancel);
    final origin = 'http://${server.address.address}:${server.port}';
    await HttpOverrides.runWithHttpOverrides(() async {
      expect((await loadTachieManifest('$origin/a/manifest.json')).baseSprite, '$origin/a/portrait.webp');
      await expectLater(loadTachieManifest('$origin/missing.json'), throwsA(_manifestError('manifest-load-failed')));
      final refusing = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final refusedPort = refusing.port;
      await refusing.close();
      await expectLater(loadTachieManifest('http://127.0.0.1:$refusedPort/manifest.json'),
        throwsA(_manifestError('manifest-load-failed')));
    }, _LoopbackHttp());
  });

  testWidgets('base-only characters and closed-only mouths keep real images', (tester) async {
    final render = StageRenderState();
    addTearDown(render.dispose);
    await _pumpSprite(tester, manifest: TachieManifest.parse({'baseSprite': 'base.png', 'mouthSprites': {'closed': 'closed.png'}}),
      render: render, weight: .7, actorId: null, mediaReduced: true);
    expect(_sprite('base.png'), findsOneWidget);
    expect(_sprite('closed.png'), findsNothing);
    render.setShowModel(false);
    await tester.pump();
    expect(_sprite('base.png'), findsNothing);
    render.setShowModel(true);
    await tester.pump();
    expect(_sprite('base.png'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('image resolution uses real platform providers without placeholder art', () {
    expect(tachieImageProvider('https://example.test/a.png'), isA<NetworkImage>());
    expect(tachieImageProvider('http://example.test/a.png'), isA<NetworkImage>());
    expect(tachieImageProvider('/models/a.png'), isA<FileImage>());
    expect((tachieImageProvider('file:///models/a.png') as FileImage).file.path, '/models/a.png');
    expect((tachieImageProvider('asset:portraits/a.png') as AssetImage).assetName, 'portraits/a.png');
  });

  testWidgets('ModelStage retargets private cue state and changes active outfits live', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(action: action, ok: true, data: {'card': _card(_descriptor())});
    Widget stage(String actor, Set<String> layers) => MaterialApp(home: MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: ModelStage(client: client, cardId: 'same-card', actorId: actor,
        activeOutfitLayerIds: layers, tachieImageProviderFactory: (_) => _pixel),
    ));
    await tester.pumpWidget(stage('a', {'coat'}));
    await tester.pump();
    await tester.pump();
    client.emitEvent(const GatewayEventFrame(topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {
      'tag': 'happy', 'kind': 'emotion', 'intensity': 1, 'actor_id': 'a', 'seq': 10, 'ts_ms': 10,
    }));
    await tester.pump();
    expect(_sprite('happy.webp'), findsOneWidget);
    await tester.pumpWidget(stage('b', {'hat'}));
    expect(_sprite('hat.png'), findsOneWidget);
    expect(_sprite('coat.png'), findsNothing);
    client.emitEvent(const GatewayEventFrame(topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {
      'tag': 'happy', 'kind': 'emotion', 'intensity': 1, 'actor_id': 'b', 'seq': 1, 'ts_ms': 1,
    }));
    await tester.pump();
    expect(_sprite('happy.webp'), findsOneWidget);
    client.emitEvent(const GatewayEventFrame(topic: EventTopic.settingsChanged, rawTopic: 'settings.changed', data: {}));
    client.emitEvent(const GatewayEventFrame(topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {'tag': 1}));
    await tester.pumpWidget(const SizedBox.shrink());
    expect(client.listeners, isEmpty);
  });

  testWidgets('ModelStage routes inline Tachie on every host without native backends', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(action: action, ok: true, data: {'card': _card(_descriptor())});
    for (final platform in TargetPlatform.values) {
      debugDefaultTargetPlatformOverride = platform;
      try {
        await tester.pumpWidget(MaterialApp(home: MediaQuery(
          data: const MediaQueryData(disableAnimations: true),
          child: ModelStage(
            key: ValueKey(platform), client: client, cardId: 'sprite',
            backends: ModelBackendRegistry({}),
            tachieImageProviderFactory: (_) => _pixel,
          ),
        )));
        await tester.pump();
        await tester.pump();
        expect(find.byType(TachieSpriteStage), findsOneWidget);
        expect(find.byType(NativeModelSurface), findsNothing);
        expect(_sprite('neutral.png'), findsOneWidget);
        client.emitEvent(const GatewayEventFrame(topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {
          'tag': 'happy', 'kind': 'emotion', 'intensity': 1, 'actor_id': 'a', 'seq': 1, 'ts_ms': 1,
        }));
        await tester.pump();
        expect(_sprite('happy.webp'), findsOneWidget);
        await tester.pumpWidget(const SizedBox.shrink());
      } finally {
        debugDefaultTargetPlatformOverride = null;
      }
    }
    expect(client.listeners, isEmpty);
  });

  testWidgets('catalog image pointers route without a manifest or native runtime', (tester) async {
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(action: action, ok: true, data:
      action == 'cards.get' ? {
        'card': {'extensions': {'airi': {'displayModelId': 'portrait'}}},
      } : {
        'id': 'portrait', 'name': 'Portrait', 'format': 'tachie-image', 'source': 'file', 'file': 'plain.jpg', 'url': '',
      });
    await tester.pumpWidget(MaterialApp(home: MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: ModelStage(client: client, cardId: 'catalog', tachieImageProviderFactory: (_) => _pixel),
    )));
    await tester.pump();
    await tester.pump();
    expect(_sprite('plain.jpg'), findsOneWidget);
    expect(find.byType(NativeModelSurface), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('ModelStage reads JSON manifests relative to their file and reports invalid art', (tester) async {
    final directory = Directory.systemTemp.createTempSync('tachie-stage-');
    addTearDown(() => directory.deleteSync(recursive: true));
    final file = File('${directory.path}/manifest.json')..writeAsStringSync(jsonEncode(_descriptor()));
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Object? descriptor = {'file': file.path};
    client.onCall = (action, payload) => RpcReply(action: action, ok: true, data: {'card': _card(descriptor)});
    await tester.runAsync(() async {
      await tester.pumpWidget(MaterialApp(home: ModelStage(
        client: client, cardId: 'manifest', tachieImageProviderFactory: (_) => _pixel,
      )));
      await tester.widget<FutureBuilder<DisplayModel>>(
        find.byType(FutureBuilder<DisplayModel>)).future!;
    });
    await tester.pump();
    await tester.pump();
    expect(find.byType(TachieSpriteStage), findsOneWidget,
      reason: tester.widgetList<Text>(find.byType(Text)).map((text) => text.data).join('\n'));
    expect(_sprite(file.uri.resolve('neutral.png').toString()), findsOneWidget);
    descriptor = {'expressions': {'happy': 'h.png'}};
    await tester.pumpWidget(MaterialApp(home: ModelStage(
      client: client, cardId: 'invalid', tachieImageProviderFactory: (_) => _pixel,
    )));
    await tester.pump();
    await tester.pump();
    expect(find.text('missing-sprite'), findsOneWidget);
    expect(find.byType(TachieSpriteStage), findsNothing);
    expect(find.text('No display model'), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
