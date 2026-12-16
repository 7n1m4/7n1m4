// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/stage_capabilities_runtime.dart';
import 'package:anima_control/features/stage/stage_control_strip_state.dart';
import 'package:anima_control/features/stage/stage_screen.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';

Map<String, dynamic> _card(List<Object?> outfits, {String? modelId}) => {
  'data': {
    'extensions': {
      'airi': {
        'outfits': outfits,
        if (modelId != null) 'active_state': {'displayModelId': modelId},
      },
    },
  },
};

Map<String, dynamic> _outfit(
  String id, {
  String type = 'base',
  Map<String, double> expressions = const {},
  List<String> meshes = const [],
  bool enabled = false,
}) => {
  'id': id,
  'name': id,
  'type': type,
  'expressions': expressions,
  'meshes': meshes,
  'defaultEnabled': enabled,
};

class _CapabilitiesClient extends FakeChatClient {
  Map<String, dynamic> stageModel = {};
  final Map<String, Map<String, dynamic>> cards = {};
  final List<String> cardReads = [];
  Completer<Map<String, dynamic>>? nextSettings;
  bool failSettings = false;

  @override
  Future<Map<String, dynamic>> settingsGet(String section) async {
    if (section != 'stage-model') return {};
    if (failSettings) throw StateError('unavailable');
    final next = nextSettings;
    nextSettings = null;
    return next == null ? stageModel : next.future;
  }

  @override
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    cardReads.add(id);
    return cards[id];
  }
}

void _settingsChanged(_CapabilitiesClient client, String section) {
  client.emitEvent(GatewayEventFrame(
    topic: EventTopic.settingsChanged,
    rawTopic: 'settings.changed',
    data: {'section': section},
  ));
}

GatewayEventFrame _vfxCue(String tag, {int seq = 1, String kind = 'emotion',
  String actorId = 'actor', int? durationMs, String? sessionId}) => GatewayEventFrame(
  topic: EventTopic.emotionTag,
  rawTopic: 'emotion.tag',
  data: {
    'tag': tag, 'kind': kind, 'intensity': 0.8, 'actor_id': actorId,
    'seq': seq, 'ts_ms': 1000 + seq,
    if (durationMs != null) 'duration_ms': durationMs,
    if (sessionId != null) 'session_id': sessionId,
  },
);

void main() {
  group('saved model capabilities', () {
    test('labels and raw keys resolve case-insensitively; unusable rows are denied', () {
      final runtime = StageCapabilitiesRuntime(model: {
        'expressionCapabilities': [
          {'rawKey': 'Fcl_ALL_Joy', 'label': 'Happy', 'usable': true},
          {'rawKey': 'eyeBlink', 'label': 'Blink', 'usable': false},
        ],
        'motionCapabilities': [
          {'rawKey': 'body_wave', 'label': 'Wave', 'usable': true},
          {'rawKey': 'debug_pose', 'label': 'Debug', 'usable': false},
        ],
      });
      expect(runtime.resolveExpression('HAPPY')?.rawKey, 'Fcl_ALL_Joy');
      expect(runtime.resolveExpression('fcl_all_joy')?.label, 'Happy');
      expect(runtime.resolvePlayableExpression('happy'), 'Fcl_ALL_Joy');
      expect(runtime.resolveExpression('blink')?.usable, isFalse);
      expect(runtime.resolvePlayableExpression('eyeBLINK'), isNull);
      expect(runtime.resolveMotion('WAVE')?.rawKey, 'body_wave');
      expect(runtime.resolveMotion('BODY_WAVE')?.label, 'Wave');
      expect(runtime.resolvePlayableMotion('wave'), 'body_wave');
      expect(runtime.resolveMotion('debug')?.usable, isFalse);
      expect(runtime.resolvePlayableMotion('DEBUG_POSE'), isNull);
      expect(runtime.resolvePlayableExpression('unknown'), isNull);
      expect(runtime.resolvePlayableMotion('unknown'), isNull);
    });

    test('absent metadata passes unknown tags through without renaming them', () {
      final runtime = StageCapabilitiesRuntime();
      expect(runtime.resolveExpression('CustomTag')?.rawKey, 'CustomTag');
      expect(runtime.resolveExpression('CustomTag')?.usable, isTrue);
      expect(runtime.resolvePlayableExpression('CustomTag'), 'CustomTag');
      expect(runtime.resolveMotion('CustomMotion')?.label, 'CustomMotion');
      expect(runtime.resolvePlayableMotion('CustomMotion'), 'CustomMotion');
    });

    test('invalid metadata rows are ignored while valid fallback labels remain playable', () {
      final runtime = StageCapabilitiesRuntime(model: {
        'expressionCapabilities': [null, {'rawKey': 7}, {'rawKey': ' '}, {'rawKey': 'joy'}],
        'motionCapabilities': [{'rawKey': 'wave', 'label': 9, 'usable': 'yes'}],
        'outfits': [null, {'id': 7}, {'id': ' '}, {'id': 'plain', 'name': '',
          'expressions': {'': 1, 'finite': 0.5, 'bad': double.nan, 'wrong': 'x'},
          'meshes': ['body', '', 7]}],
        'vfxMappings': {7: ['bad'], 'wrong': 4, ' ': ['empty'], 'ice': [7, '', 'COLD', 'cold']},
      });
      expect(runtime.resolvePlayableExpression('joy'), 'joy');
      expect(runtime.resolveExpression(' '), isNull);
      expect(runtime.resolvePlayableMotion('wave'), 'wave');
      expect(runtime.outfits.single.name, 'plain');
      expect(runtime.outfits.single.expressions, {'finite': 0.5});
      expect(runtime.outfits.single.meshes, ['body']);
      expect(runtime.isOutfitActive('missing'), isFalse);
      expect(runtime.resolveVfx('COLD')?.archetype, 'ice');
      expect(runtime.resolveVfx('ice')?.archetype, 'ice');
      expect(runtime.resolveVfx(' '), isNull);
      expect(StageCapabilitiesRuntime().resolveExpression(' '), isNull);
    });

    test('flat and wrapped model ids resolve with canonical field precedence', () {
      final section = <String, dynamic>{'catalog': [null, {'id': 'other'},
        {'id': 'chosen', 'expressionCapabilities': [{'rawKey': 'chosen'}]}]};
      for (final airi in [
        {'modules': {'displayModelId': 'chosen'}},
        {'active_state': {'displayModelId': ''}, 'modules': {'displayModelId': ''}, 'displayModelId': 'chosen'},
      ]) {
        final runtime = StageCapabilitiesRuntime.fromSettings(
          card: {'extensions': {'airi': airi}}, stageModel: section);
        expect(runtime.resolvePlayableExpression('chosen'), 'chosen');
        expect(runtime.resolvePlayableExpression('not-chosen'), isNull);
      }
      final runtime = StageCapabilitiesRuntime.fromSettings(card: {
        'extensions': {'airi': {'displayModelId': ' ', 'outfits': [_outfit('flat', enabled: true)]}},
        'data': {'extensions': {}},
      });
      expect(runtime.activeOutfitIds, {'flat'});
      expect(runtime.resolvePlayableExpression('unmapped'), 'unmapped');
    });

    test('active catalog row follows card identity, not an unrelated global selection', () {
      final runtime = StageCapabilitiesRuntime.fromSettings(
        card: _card([], modelId: 'mine'),
        stageModel: {
          'modelId': 'other',
          'catalog': [
            {'id': 'other', 'expressionCapabilities': [{'rawKey': 'wrong'}]},
            {'id': 'mine', 'expressionCapabilities': [{'rawKey': 'joy', 'label': ''}]},
          ],
        },
      );
      expect(runtime.resolveExpression('joy')?.label, 'joy');
      expect(runtime.resolveExpression('wrong'), isNull);
    });
  });

  group('saved VFX bindings', () {
    test('saved mappings win before defaults and augment them; direct names always work', () {
      final runtime = StageCapabilitiesRuntime(model: {
        'vfxMappings': {
          'magic': ['angry', 'Celebration', 'shared'],
          'fire': ['shared'],
        },
      });
      expect(runtime.resolveVfx('ANGRY')?.archetype, 'magic');
      expect(runtime.resolveVfx('celebration')?.archetype, 'magic');
      expect(runtime.resolveVfx('shared')?.archetype, 'magic');
      expect(runtime.resolveVfx('calm')?.archetype, 'verdant');
      expect(runtime.resolveVfx('spark')?.archetype, 'electric');
      expect(runtime.resolveVfx('burn')?.archetype, 'fire');
      expect(runtime.resolveVfx('think')?.archetype, 'magic');
      for (final archetype in ['fire', 'electric', 'magic', 'verdant']) {
        expect(runtime.resolveVfx(archetype.toUpperCase())?.archetype, archetype);
      }
      expect(runtime.resolveVfx('magic')?.duration, const Duration(milliseconds: 4000));
      expect(runtime.resolveVfx('magic', duration: const Duration(milliseconds: 75))?.duration,
        const Duration(milliseconds: 75));
      expect(runtime.resolveVfx('not a keyword'), isNull);
      expect(runtime.resolveVfx('angry-ish'), isNull);
    });
  });

  group('card expression outfits and model mesh slots', () {
    test('initial defaults are applied and base replacement clears sibling channels', () {
      final runtime = StageCapabilitiesRuntime(
        model: {'outfits': [
          _outfit('mesh', type: 'overlay', meshes: ['hair'], enabled: true),
          _outfit('hidden', type: 'overlay', meshes: ['hat']),
        ]},
        card: _card([
          _outfit('casual', expressions: {'casual': 1}, meshes: ['dress'], enabled: true),
          _outfit('formal', expressions: {'formal': 0.8}, meshes: ['suit']),
          _outfit('glasses', type: 'overlay', expressions: {'glasses': 0.7}, meshes: ['lens']),
        ]),
      );
      expect(runtime.initialActiveOutfits(), {'mesh', 'casual'});
      expect(runtime.activeOutfitIds, {'mesh', 'casual'});
      expect(runtime.activeExpressionWeights, {'casual': 1, 'formal': 0, 'glasses': 0});
      expect(runtime.meshVisibility, {'hair': true, 'hat': false, 'dress': true, 'suit': false, 'lens': false});
      runtime.toggleOutfit('formal');
      expect(runtime.activeOutfitIds, {'mesh', 'formal'});
      expect(runtime.activeExpressionWeights, {'casual': 0, 'formal': 0.8, 'glasses': 0});
      expect(runtime.meshVisibility['dress'], isFalse);
      expect(runtime.meshVisibility['suit'], isTrue);
      runtime.toggleOutfit('formal');
      expect(runtime.activeOutfitIds, {'mesh', 'formal'}, reason: 'base selection is not an off toggle');
    });

    test('overlays toggle cleanly, shared meshes remain visible, and exposed snapshots are immutable', () {
      final runtime = StageCapabilitiesRuntime(card: _card([
        _outfit('base', expressions: {'costume': 1}, meshes: ['body'], enabled: true),
        _outfit('overlay', type: 'overlay', expressions: {'accessory': 0.6}, meshes: ['body', 'ribbon']),
      ]));
      final previous = runtime.activeExpressionWeights;
      runtime.toggleOutfit('overlay');
      expect(runtime.isOutfitActive('overlay'), isTrue);
      expect(runtime.activeExpressionWeights['accessory'], 0.6);
      expect(runtime.meshVisibility['ribbon'], isTrue);
      runtime.toggleOutfit('overlay');
      expect(runtime.isOutfitActive('overlay'), isFalse);
      expect(runtime.activeExpressionWeights['accessory'], 0);
      expect(runtime.meshVisibility, {'body': true, 'ribbon': false});
      expect(previous['accessory'], 0);
      expect(() => runtime.meshVisibility['body'] = false, throwsUnsupportedError);
      expect(runtime.toggleOutfit('missing'), isFalse);
    });

    test('overlay activity uses a strict 0.05 expression tolerance', () {
      final runtime = StageCapabilitiesRuntime(card: _card([
        _outfit('near', type: 'overlay', expressions: {'shared': 0.75}, enabled: true),
        _outfit('above', type: 'overlay', expressions: {'shared': 0.78125}, enabled: true),
        _outfit('far', type: 'overlay', expressions: {'separate': 0.5}, enabled: true),
        _outfit('override', type: 'overlay', expressions: {'separate': 0.5625}, enabled: true),
      ]));
      expect(runtime.isOutfitActive('near'), isTrue);
      expect(runtime.isOutfitActive('far'), isFalse);
      runtime.toggleOutfit('near');
      expect(runtime.activeOutfitIds, isNot(contains('near')));
      runtime.toggleOutfit('far');
      expect(runtime.isOutfitActive('far'), isTrue);
      expect(runtime.activeExpressionWeights['separate'], 0.5);
    });

    test('selecting a default base clears other default bases even when already active', () {
      final runtime = StageCapabilitiesRuntime(card: _card([
        _outfit('first', expressions: {'first': 1}, enabled: true),
        _outfit('second', expressions: {'second': 1}, enabled: true),
      ]));
      expect(runtime.initialActiveOutfits(), {'first', 'second'});
      expect(runtime.toggleOutfit('first'), isTrue);
      expect(runtime.activeOutfitIds, {'first'});
      expect(runtime.activeExpressionWeights, {'first': 1, 'second': 0});
    });

    test('all explicit defaults activate and card rows override matching model ids', () {
      final runtime = StageCapabilitiesRuntime(model: {'outfits': [
        _outfit('same', meshes: ['old'], enabled: true),
        _outfit('model', meshes: ['model'], enabled: true),
      ]}, card: _card([
        {..._outfit('same', expressions: {'new': 1}, enabled: true), 'icon': 'shirt', 'tag': 'dress'},
        _outfit('second', enabled: true),
      ]));
      expect(runtime.initialActiveOutfits(), {'same', 'model', 'second'});
      expect(runtime.outfits.first.icon, 'shirt');
      expect(runtime.outfits.first.tag, 'dress');
      expect(runtime.meshVisibility, {'model': true});
      expect(runtime.activeExpressionWeights, {'new': 1});
    });
  });

  group('StageScreen saved metadata integration', () {
    late _CapabilitiesClient client;
    final published = <StageCapabilitiesRuntime>[];
    final weights = <Map<String, double>>[];
    final meshes = <Map<String, bool>>[];

    setUp(() {
      client = _CapabilitiesClient();
      published.clear(); weights.clear(); meshes.clear();
      client.cards['card'] = _card([
        _outfit('Casual', expressions: {'casual': 1}, enabled: true),
        _outfit('Formal', expressions: {'formal': 1}),
      ]);
      client.stageModel = {
        'modelId': 'selected',
        'catalog': [{
          'id': 'selected',
          'expressionCapabilities': [{'rawKey': 'raw_joy', 'label': 'Joy'}],
          'motionCapabilities': [{'rawKey': 'raw_wave', 'label': 'Wave'}],
          'vfxMappings': {'magic': ['celebrate']},
          'outfits': [_outfit('Hat', type: 'overlay', meshes: ['hat'])],
        }],
      };
    });
    tearDown(() => client.dispose());

    Widget stage({String? cardId = 'card', bool reducedMotion = false,
      _CapabilitiesClient? daemon, String? sessionId}) => MaterialApp(
      home: MediaQuery(
        data: MediaQueryData(disableAnimations: reducedMotion),
        child: Scaffold(body: StageScreen(
          client: daemon ?? client, cardId: cardId, actorId: 'actor',
          boundSessionId: sessionId,
          stripState: StageControlStripState(),
          onCapabilitiesChanged: published.add,
          onOutfitExpressionWeightsChanged: weights.add,
          onOutfitMeshVisibilityChanged: meshes.add,
        )),
      ),
    );

    Future<void> settle(WidgetTester tester) async {
      for (var i = 0; i < 5; i++) { await tester.pump(); }
    }

    testWidgets('connect hydrates card and catalog; switcher publishes live outfit state', (tester) async {
      await tester.pumpWidget(stage());
      expect(find.byKey(const Key('stage-outfits-switcher')), findsNothing);
      client.emitStatus(DaemonConnectionState.connected);
      await settle(tester);
      expect(find.byKey(const Key('stage-outfits-switcher')), findsOneWidget);
      expect(published.last.resolvePlayableExpression('Joy'), 'raw_joy');
      expect(published.last.resolvePlayableMotion('Wave'), 'raw_wave');
      expect(weights.last, {'casual': 1, 'formal': 0});
      expect(meshes.last, {'hat': false});
      await tester.tap(find.byKey(const Key('stage-outfits-switcher')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('stage-outfit-Formal')));
      await tester.pumpAndSettle();
      expect(weights.last, {'casual': 0, 'formal': 1});
      expect(published.last.activeOutfitIds, {'Formal'});
      await tester.tap(find.byKey(const Key('stage-outfits-switcher')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const Key('stage-outfit-Hat')));
      await tester.pumpAndSettle();
      expect(meshes.last, {'hat': true});
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('saved keywords trigger bounded auras with replacement and reduced-motion support', (tester) async {
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpWidget(stage(reducedMotion: true));
      await settle(tester);
      client.emitEvent(_vfxCue('celebrate'));
      await tester.pump();
      expect(find.byKey(const Key('stage-vfx-aura')), findsOneWidget);
      expect(find.text('VFX magic'), findsOneWidget);
      final aura = tester.widget<AnimatedContainer>(find.byKey(const Key('stage-vfx-aura')));
      expect(aura.duration, Duration.zero);
      await tester.pump(const Duration(milliseconds: 3900));
      expect(find.text('VFX magic'), findsOneWidget);
      client.emitEvent(_vfxCue('fire', seq: 2, kind: 'vfx', durationMs: 250));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 150));
      expect(find.text('VFX fire'), findsOneWidget);
      await tester.pump(const Duration(milliseconds: 100));
      expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
      client.emitEvent(_vfxCue('magic', seq: 3, kind: 'vfx'));
      await tester.pump();
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pump(const Duration(seconds: 5));
      expect(tester.takeException(), isNull);
    });

    testWidgets('actor/session mismatch, replay, unknown keywords, and motion do not trigger VFX', (tester) async {
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpWidget(stage(sessionId: 's1'));
      await settle(tester);
      client.emitEvent(_vfxCue('fire', actorId: 'other'));
      client.emitEvent(_vfxCue('fire', sessionId: 's2'));
      client.emitEvent(_vfxCue('fire', kind: 'motion', seq: 2));
      client.emitEvent(_vfxCue('not-mapped', seq: 3));
      await tester.pump();
      expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
      client.emitEvent(_vfxCue('magic', kind: 'vfx', seq: 4, durationMs: 10));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 20));
      client.emitEvent(_vfxCue('fire', kind: 'vfx', seq: 4));
      await tester.pump();
      expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('settings changes and card switch rehydrate without stale replies or stale auras', (tester) async {
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpWidget(stage());
      await settle(tester);
      final old = Completer<Map<String, dynamic>>();
      client.nextSettings = old;
      _settingsChanged(client, 'stage-model');
      client.cards['other'] = _card([_outfit('New', enabled: true)]);
      client.stageModel = {};
      await tester.pumpWidget(stage(cardId: 'other'));
      await settle(tester);
      old.complete({'catalog': [{'id': 'selected', 'outfits': [_outfit('Stale')]}], 'modelId': 'selected'});
      await settle(tester);
      expect(published.last.activeOutfitIds, {'New'});
      expect(published.last.outfits.map((outfit) => outfit.id), ['New']);
      client.cards['other'] = _card([]);
      _settingsChanged(client, 'cards');
      await settle(tester);
      expect(find.byKey(const Key('stage-outfits-switcher')), findsNothing);
      client.emitEvent(_vfxCue('fire', kind: 'vfx'));
      await tester.pump();
      client.emitStatus(DaemonConnectionState.disconnected);
      await settle(tester);
      expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('VFX seconds, default colors and custom archetypes retain finite lifetimes', (tester) async {
      client.stageModel['catalog'][0]['vfxMappings']['ice'] = ['cold'];
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpWidget(stage());
      await settle(tester);
      client.emitEvent(const GatewayEventFrame(
        topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {}));
      for (final (seq, tag) in [(1, 'electric'), (2, 'verdant'), (3, 'cold')]) {
        client.emitEvent(GatewayEventFrame(
          topic: EventTopic.emotionTag, rawTopic: 'emotion.tag', data: {
            'tag': tag, 'kind': 'vfx', 'intensity': 1, 'actor_id': 'actor',
            'seq': seq, 'ts_ms': seq, 'duration': 0.025,
          }));
        await tester.pump();
        expect(find.byKey(const Key('stage-vfx-aura')), findsOneWidget);
        final aura = tester.widget<AnimatedContainer>(find.byKey(const Key('stage-vfx-aura')));
        expect(aura.duration, isNot(Duration.zero));
        expect(find.text('VFX ${tag == 'cold' ? 'ice' : tag}'), findsOneWidget);
        await tester.pump(const Duration(milliseconds: 25));
        expect(find.byKey(const Key('stage-vfx-aura')), findsNothing);
      }
      await tester.pumpWidget(const SizedBox.shrink());
    });

    testWidgets('unreadable settings keep loaded state; reconnect and client changes reload', (tester) async {
      client.emitStatus(DaemonConnectionState.connected);
      await tester.pumpWidget(stage());
      await settle(tester);
      client.failSettings = true;
      _settingsChanged(client, 'stage-model');
      await settle(tester);
      expect(published.last.activeOutfitIds, {'Casual'});
      client.failSettings = false;
      client.emitStatus(DaemonConnectionState.disconnected);
      client.emitStatus(DaemonConnectionState.connected);
      await settle(tester);
      final replacement = _CapabilitiesClient()..emitStatus(DaemonConnectionState.connected);
      addTearDown(replacement.dispose);
      await tester.pumpWidget(stage(daemon: replacement, cardId: null));
      await settle(tester);
      expect(find.byKey(const Key('stage-outfits-switcher')), findsNothing);
      expect(published.last.outfits, isEmpty);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  });
}
