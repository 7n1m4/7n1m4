// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/chat/chat_screen.dart';
import 'package:anima_control/main.dart' show createAnimaApp, createSpeechQueue;
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';
import 'package:anima_control/speech/tts_chunker.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import '../support/fakes.dart';

Future<void> _drain() async {
  for (var i = 0; i < 40; i++) {
    await Future<void>.value();
  }
}

class _PreparedAudio {
  final synthesized = <String>[];
  final played = <String>[];
  final aborts = <String, AbortHandle>{};
  final synthesisGates = <String, Completer<void>>{};
  final playbackGates = <String, Completer<void>>{};

  Future<SpeechPlayback> prepare(String text, {AbortHandle? abort}) async {
    synthesized.add(text);
    aborts[text] = abort!;
    final synthesis = synthesisGates[text];
    if (synthesis != null) await synthesis.future;
    return () async {
      played.add(text);
      final playback = playbackGates[text];
      if (playback != null) await playback.future;
    };
  }
}

class _Engine extends TtsEngine {
  final synthesized = <String>[];
  PcmSource? source;
  Object? failure;
  @override
  String get id => 'streaming-test';
  @override
  int get sampleRate => 100;
  @override
  Future<Float32List> synthesize(String text) async => Float32List(0);
  @override
  Future<PcmSource> synthesizeToSource(String text) async {
    synthesized.add(text);
    if (failure != null) throw failure!;
    return source ?? MemoryPcmSource(sampleRate: 100, channels: 1, samples: [0.5]);
  }
  @override
  void dispose() {}
}

class _Player extends PcmPlayer {
  _Player() : super(queuedPlay: (_) async {});
  final played = <Uint8List>[];
  final firstPlayback = Completer<void>();
  int stops = 0;
  @override
  Future<void> stop() async {
    stops++;
    if (!firstPlayback.isCompleted) firstPlayback.complete();
  }
  @override
  Future<void> playToEnd(Uint8List bytes, {int sampleRate = 24000}) async {
    played.add(bytes);
    if (played.length == 1) await firstPlayback.future;
  }
}

class _GatedController extends LipSyncController {
  _GatedController(TtsEngine engine) : super(actorId: 'test', engine: engine);
  final feedStarted = Completer<void>();
  final feedGate = Completer<void>();
  @override
  Future<void> feed(PcmSource source, {AbortHandle? abort}) async {
    feedStarted.complete();
    await feedGate.future;
  }
}

Future<FakeChatClient> _chat(
  WidgetTester tester, {
  SpeechIntentQueue? queue,
  bool inherited = false,
  void Function(String)? onAssistantReply,
  VoidCallback? onStop,
  ChatPacingPorts? pacing,
}) async {
  final client = FakeChatClient();
  addTearDown(client.dispose);
  client.onCall = (action, payload) {
    Map<String, dynamic> data = {};
    if (action == 'chat.send') {
      data = {'sessionId': 's1', 'messageId': 'm-1', 'accepted': true};
    } else if (pacing != null && action == 'settings.get') {
      data = {'settings': switch (payload?['section']) {
        'speech' => {'activeProvider': 'speech-test'},
        'cards' => {'activeCardId': 'card-1'},
        _ => <String, dynamic>{},
      }};
    } else if (pacing != null && action == 'cards.list') {
      data = {'cards': [{'id': 'card-1', 'name': 'Nova'}]};
    } else if (pacing != null && action == 'cards.get') {
      data = {'card': {'data': {'extensions': {'airi': {'acting': {'pacing': {
        'enabled': true, 'armMinMs': 900, 'armMaxMs': 900,
        'fillers': [{'enabled': true, 'category': 'generic', 'text': 'Let me think.'}],
      }}}}}}};
    }
    return RpcReply(action: action, ok: true, data: data);
  };
  client.emitStatus(DaemonConnectionState.connected);
  Widget screen = ChatScreen(
    client: client,
    speechQueue: inherited ? null : queue,
    onAssistantReply: onAssistantReply,
    onStopSpeech: inherited ? null : onStop,
    pacingPorts: pacing,
  );
  if (inherited) {
    screen = ChatSpeechScope(queue: queue!, onStopSpeech: onStop, child: screen);
  }
  await tester.pumpWidget(MaterialApp(home: Scaffold(body: screen)));
  await tester.pump();
  await tester.enterText(find.byType(TextField), 'hi');
  tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send)).onPressed!();
  await tester.pump();
  await tester.pump();
  return client;
}

void main() {
  group('TtsChunker', () {
    test('emits English and CJK sentences before flush', () {
      final chunker = TtsChunker(minChunkChars: 1);
      expect(chunker.push('Hello world. How are you?很好。再见！真的？等等…'),
          ['Hello world.', 'How are you?', '很好。', '再见！', '真的？', '等等…']);
      expect(chunker.flush(), isEmpty);
    });

    test('coalesces short sentences and paragraphs, flush releases short tail', () {
      final chunker = TtsChunker(minChunkChars: 12);
      expect(chunker.push('Hi! '), isEmpty);
      expect(chunker.push('How are you?\n\nA paragraph without punctuation\n\nend'),
          ['Hi! How are you?', 'A paragraph without punctuation']);
      expect(chunker.flush(), ['end']);
      expect(chunker.flush(), isEmpty);
    });

    test('guards abbreviations decimals and URLs across token boundaries', () {
      final chunker = TtsChunker(minChunkChars: 1);
      expect(chunker.push('Dr.'), isEmpty);
      expect(chunker.push(' Smith measured 3.'), isEmpty);
      expect(chunker.push('14, e.g.'), isEmpty);
      expect(chunker.push(' with Mr. Jones at https://example.'), isEmpty);
      expect(chunker.push('com/a?q=one. All done!'), [
        'Dr. Smith measured 3.14, e.g. with Mr. Jones at https://example.com/a?q=one.',
        'All done!',
      ]);
      expect(chunker.flush(), isEmpty);
    });

    test('strips split ACT markers and incomplete marker tails', () {
      final chunker = TtsChunker(minChunkChars: 1);
      expect(chunker.push('Hello <'), isEmpty);
      expect(chunker.push('|ACT:joy'), isEmpty);
      expect(chunker.push('|'), isEmpty);
      expect(chunker.push('> world! <|ACT:unfinished'), ['Hello world!']);
      expect(chunker.flush(), isEmpty);
      expect(chunker.push('Next sentence!'), ['Next sentence!']);
    });

    test('ignores split fenced code, punctuation and empty fragments', () {
      final chunker = TtsChunker(minChunkChars: 1);
      expect(chunker.push('!!! …\n\n``'), isEmpty);
      expect(chunker.push('`dart\nprint("Never speak!");\n``'), isEmpty);
      expect(chunker.push('`Actual prose! ~~~py\nsecret?\n~~~ More prose.'),
          ['Actual prose!', 'More prose.']);
      expect(chunker.flush(), isEmpty);
    });

    test('soft-splits long run-ons at clauses and spaces within hard maximum', () {
      final chunker = TtsChunker(minChunkChars: 5, maxChunkChars: 30);
      expect(chunker.push('This is the first clause, and this is a long final clause'),
          ['This is the first clause,', 'and this is a long final']);
      expect(chunker.flush(), ['clause']);
      final spaces = TtsChunker(minChunkChars: 3, maxChunkChars: 12);
      expect(spaces.push('alpha beta gamma delta'), ['alpha beta']);
      expect(spaces.flush(), ['gamma delta']);
      final unbroken = TtsChunker(minChunkChars: 1, maxChunkChars: 8);
      expect(unbroken.push('abcdefghijklmnopq'), ['abcdefgh', 'ijklmnop']);
      expect(unbroken.flush(), ['q']);
    });

    test('reset discards both buffered prose and unfinished control regions', () {
      final chunker = TtsChunker();
      chunker.push('Discard this <|ACT:hidden');
      chunker.reset();
      expect(chunker.flush(), isEmpty);
      expect(chunker.push('A clean next sentence.'), ['A clean next sentence.']);
      chunker.push('```unfinished');
      chunker.reset();
      expect(chunker.push('A second clean sentence!'), ['A second clean sentence!']);
    });

    test('flush strips unfinished fence/marker and constructor limits clamp', () {
      final chunker = TtsChunker(minChunkChars: 1);
      expect(chunker.push('before <|unfinished'), isEmpty);
      expect(chunker.flush(), ['before']);
      expect(chunker.push('after ```hidden'), isEmpty);
      expect(chunker.flush(), ['after']);
      final tiny = TtsChunker(minChunkChars: 0, maxChunkChars: 0);
      expect(tiny.push('ab'), ['a']);
      expect(tiny.flush(), ['b']);
    });
  });

  test('chunker keeps Unicode characters intact and flushes stray delimiter prefixes', () {
    final chunker = TtsChunker(minChunkChars: 1, maxChunkChars: 3);
    expect(chunker.push('ab😀c'), ['ab']);
    expect(chunker.flush(), ['😀c']);
    final formatting = TtsChunker();
    expect(formatting.push('hello `'), isEmpty);
    expect(formatting.flush(), ['hello']);
  });

  group('prepared speech queue', () {
    test('lookahead synthesizes during playback but plays in strict order', () async {
      final audio = _PreparedAudio();
      audio.playbackGates['1'] = Completer<void>();
      audio.synthesisGates['2'] = Completer<void>();
      final queue = SpeechIntentQueue.prepared(prepare: audio.prepare);
      queue.openIntent(text: '1');
      await _drain();
      expect(audio.played, ['1']);
      queue.openIntent(text: '2');
      queue.openIntent(text: '3');
      await _drain();
      expect(audio.synthesized, ['1', '2', '3']);
      expect(audio.played, ['1']);
      audio.playbackGates['1']!.complete();
      await _drain();
      expect(audio.played, ['1']); // 3 is ready, but 2 still synthesizes.
      audio.synthesisGates['2']!.complete();
      await _drain();
      expect(audio.played, ['1', '2', '3']);
    });

    test('bounds concurrent preparation and clamps zero to one', () async {
      for (final configured in [0, 2]) {
        final audio = _PreparedAudio();
        for (final text in ['1', '2', '3']) {
          audio.synthesisGates[text] = Completer<void>();
        }
        final queue = SpeechIntentQueue.prepared(
          prepare: audio.prepare, maxConcurrentSynthesis: configured,
        );
        for (final text in ['1', '2', '3']) {
          queue.openIntent(text: text);
        }
        await _drain();
        expect(audio.synthesized, configured == 0 ? ['1'] : ['1', '2']);
        audio.synthesisGates['1']!.complete();
        await _drain();
        expect(audio.synthesized.length, configured == 0 ? 2 : 3);
        queue.stopAll();
        for (final gate in audio.synthesisGates.values) {
          if (!gate.isCompleted) gate.complete();
        }
        await _drain();
      }
    });

    for (final action in ['stop', 'interrupt', 'priority-interrupt']) {
      test('$action aborts playback and every lookahead and drops queued tail', () async {
        final audio = _PreparedAudio();
        audio.playbackGates['1'] = Completer<void>();
        for (final text in ['2', '3']) {
          audio.synthesisGates[text] = Completer<void>();
        }
        final queue = SpeechIntentQueue.prepared(
          prepare: audio.prepare, maxConcurrentSynthesis: 2,
        );
        final intents = [queue.openIntent(text: '1')];
        await _drain();
        for (final text in ['2', '3', '4']) {
          intents.add(queue.openIntent(text: text));
        }
        await _drain();
        if (action == 'stop') queue.stopAll();
        if (action == 'interrupt') queue.interrupt();
        if (action == 'priority-interrupt') {
          queue.openIntent(text: 'new', behavior: IntentBehavior.interrupt);
        }
        expect(intents.every((intent) => intent.abort.isAborted), isTrue);
        await _drain();
        queue.openIntent(text: 'fresh');
        await _drain();
        expect(audio.played, action == 'priority-interrupt' ? ['1', 'new', 'fresh'] : ['1', 'fresh']);
        audio.playbackGates['1']!.complete();
        for (final gate in audio.synthesisGates.values) { gate.complete(); }
        await _drain();
        expect(audio.played, isNot(contains('2')));
        expect(audio.played, isNot(contains('3')));
        expect(audio.played, isNot(contains('4')));
      });
    }

    test('receipts record actual playback times and aborted state, not preparation', () async {
      var now = DateTime.utc(2026);
      final audio = _PreparedAudio();
      audio.playbackGates['one'] = Completer<void>();
      audio.playbackGates['two'] = Completer<void>();
      final receipts = <SpeechPlaybackReceipt>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: audio.prepare, now: () => now, onPlaybackReceipt: receipts.add,
      );
      queue.openIntent(text: 'one', intentId: 'first');
      queue.openIntent(text: 'two', intentId: 'second');
      await _drain();
      expect(receipts, isEmpty);
      now = DateTime.utc(2026, 1, 1, 0, 0, 2);
      audio.playbackGates['one']!.complete();
      await _drain();
      expect(receipts.single.intentId, 'first');
      expect(receipts.single.text, 'one');
      expect(receipts.single.startedAt, DateTime.utc(2026));
      expect(receipts.single.completedAt, now);
      expect(receipts.single.aborted, isFalse);
      now = DateTime.utc(2026, 1, 1, 0, 0, 3);
      queue.stopAll();
      await _drain();
      expect(receipts.last.intentId, 'second');
      expect(receipts.last.startedAt, DateTime.utc(2026, 1, 1, 0, 0, 2));
      expect(receipts.last.completedAt, now);
      expect(receipts.last.aborted, isTrue);
      audio.playbackGates['two']!.complete();
      await _drain();
      expect(receipts, hasLength(2));
    });

  test('negative or zero synthesis concurrency clamps to one and explicit abort never wedges', () async {
    final gate = Completer<SpeechPlayback>();
    final played = <String>[];
    final errors = <Object>[];
    final queue = SpeechIntentQueue.prepared(
      prepare: (text, {abort}) async {
        if (text == 'blocked') return gate.future;
        return () async { played.add(text); };
      },
      maxConcurrentSynthesis: 0,
      onError: (error, intent) => errors.add(error),
    );
    final blocked = queue.openIntent(text: 'blocked');
    final behind = queue.openIntent(text: 'behind');
    await _drain();
    blocked.abort.abort();
    await _drain();
    expect(played, ['behind']);
    expect(behind.canceled, isFalse);
    expect(errors, isEmpty);
    gate.completeError(StateError('late after direct abort'));
    await _drain();
    expect(errors, isEmpty);
    final fresh = SpeechIntentQueue.prepared(
      prepare: (text, {abort}) async => () async { played.add(text); },
      maxConcurrentSynthesis: -3,
    );
    fresh.openIntent(text: 'clamped');
    await _drain();
    expect(played, ['behind', 'clamped']);
  });

    test('duplicate ids cancel stale preparation and late errors stay silent', () async {
      final gate = Completer<SpeechPlayback>();
      final played = <String>[];
      final errors = <Object>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: (text, {abort}) async => text == 'old'
            ? gate.future
            : () async { played.add(text); },
        onError: (error, intent) => errors.add(error),
      );
      final stale = queue.openIntent(text: 'old', intentId: 'dup');
      queue.openIntent(text: 'new', intentId: 'dup');
      await _drain();
      expect(stale.abort.isAborted, isTrue);
      expect(played, ['new']);
      gate.completeError(StateError('late cancelled synthesis'));
      await _drain();
      expect(errors, isEmpty);
    });

    test('preparation and playback failures surface once without blocking successors', () async {
      final played = <String>[];
      final errors = <String>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: (text, {abort}) async {
          if (text == 'synthesis') throw StateError('synthesis');
          return () async {
            if (text == 'playback') throw StateError('playback');
            played.add(text);
          };
        },
        onError: (error, intent) => errors.add(intent.text),
      );
      for (final text in ['synthesis', 'playback', 'survivor']) {
        queue.openIntent(text: text);
      }
      await _drain();
      expect(errors, ['synthesis', 'playback']);
      expect(played, ['survivor']);
    });
  });

  test('legacy receipts and public prepared sink retain combined-sink behavior', () async {
    final spoken = <String>[];
    final receipts = <SpeechPlaybackReceipt>[];
    final legacy = SpeechIntentQueue(
      sink: (text, {abort}) async { spoken.add(text); },
      onPlaybackReceipt: receipts.add,
    );
    legacy.openIntent(text: 'legacy', intentId: 'legacy-id');
    await _drain();
    expect(receipts.single.intentId, 'legacy-id');
    expect(receipts.single.aborted, isFalse);
    final prepared = SpeechIntentQueue.prepared(
      prepare: (text, {abort}) async => () async { spoken.add(text); },
    );
    await prepared.sink('direct compatibility caller');
    expect(spoken, ['legacy', 'direct compatibility caller']);
  });

  test('prepared replace preserves pending intents and lower interrupt queues', () async {
    final audio = _PreparedAudio();
    audio.playbackGates['active'] = Completer<void>();
    audio.playbackGates['replacement'] = Completer<void>();
    final queue = SpeechIntentQueue.prepared(prepare: audio.prepare, now: () => DateTime.utc(2026));
    final active = queue.openIntent(text: 'active', priority: 200);
    await _drain();
    final b = queue.openIntent(text: 'B');
    final c = queue.openIntent(text: 'C');
    queue.openIntent(text: 'replacement', priority: 200, behavior: IntentBehavior.replace);
    await _drain();
    expect(active.canceled, isTrue);
    expect(b.canceled, isFalse);
    expect(c.canceled, isFalse);
    final weak = queue.openIntent(text: 'weak', priority: 0, behavior: IntentBehavior.interrupt);
    expect(weak.canceled, isFalse);
    audio.playbackGates['replacement']!.complete();
    await _drain();
    expect(audio.played, ['active', 'replacement', 'B', 'C', 'weak']);
    audio.playbackGates['active']!.complete();
  });

  test('production app binding applies loaded UST and stops the same device', () async {
    final client = FakeChatClient();
    client.emitStatus(DaemonConnectionState.connected);
    client.settingsToLoad = {'tildeReplacement': 'friend'};
    final engine = _Engine();
    final controller = LipSyncController(actorId: 'test', engine: engine);
    final player = _Player();
    addTearDown(client.dispose);
    addTearDown(controller.dispose);
    addTearDown(player.dispose);
    final scope = createAnimaApp(client, controller: controller, player: player) as ChatSpeechScope;
    await _drain();
    scope.queue.openIntent(text: 'hello');
    await _drain();
    expect(engine.synthesized, ['hello']);
    expect(player.played, hasLength(1));
    scope.onStopSpeech!();
    expect(player.stops, 1);
    await _drain();
  });

  test('production playback abort immediately stops device and never revives stale clip', () async {
    final engine = _Engine();
    final controller = LipSyncController(actorId: 'test', engine: engine);
    final player = _Player();
    addTearDown(controller.dispose);
    addTearDown(player.dispose);
    final queue = createSpeechQueue(controller, player: player);
    queue.openIntent(text: 'old');
    await _drain();
    queue.stopAll();
    queue.openIntent(text: 'new');
    await _drain();
    expect(player.stops, 1);
    expect(engine.synthesized, ['old', 'new']);
    expect(player.played, hasLength(2));
  });

  test('production abort during feed skips device playback', () async {
    final controller = _GatedController(_Engine());
    final player = _Player();
    addTearDown(controller.dispose);
    addTearDown(player.dispose);
    final queue = createSpeechQueue(controller, player: player);
    queue.openIntent(text: 'old');
    await _drain();
    expect(controller.feedStarted.isCompleted, isTrue);
    queue.stopAll();
    await _drain();
    controller.feedGate.complete();
    await _drain();
    expect(player.played, isEmpty);
    expect(player.stops, 1);
  });

  test('production empty audio and synthesis failure never fabricate playback', () async {
    final engine = _Engine()
      ..source = MemoryPcmSource(sampleRate: 100, channels: 1, samples: []);
    final controller = LipSyncController(actorId: 'test', engine: engine);
    final player = _Player();
    addTearDown(controller.dispose);
    addTearDown(player.dispose);
    final queue = createSpeechQueue(controller, player: player);
    queue.openIntent(text: 'empty');
    await _drain();
    expect(player.played, isEmpty);
    final messages = <String>[];
    final original = debugPrint;
    debugPrint = (message, {wrapWidth}) { if (message != null) messages.add(message); };
    addTearDown(() { debugPrint = original; });
    engine.failure = StateError('engine down');
    queue.openIntent(text: 'failure');
    await _drain();
    expect(messages.single, contains('engine down'));
    expect(player.played, isEmpty);
  });

  test('production factory prepares upcoming audio while device playback is open', () async {
    final engine = _Engine();
    final controller = LipSyncController(actorId: 'test', engine: engine);
    final player = _Player();
    addTearDown(controller.dispose);
    addTearDown(player.dispose);
    final queue = createSpeechQueue(controller, player: player);
    queue.openIntent(text: 'first');
    await _drain();
    expect(player.played, hasLength(1));
    queue.openIntent(text: 'second');
    await _drain();
    expect(engine.synthesized, ['first', 'second']);
    expect(player.played, hasLength(1));
    player.firstPlayback.complete();
    await _drain();
    expect(player.played, hasLength(2));
  });

  for (final inherited in [false, true]) {
    testWidgets('chat streams first sentence and flushes tail once (inherited=$inherited)', (tester) async {
      final spoken = <String>[];
      final callbacks = <String>[];
      final queue = SpeechIntentQueue(sink: (text, {abort}) async { spoken.add(text); });
      final client = await _chat(tester, queue: queue, inherited: inherited, onAssistantReply: callbacks.add);
      client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'This sentence starts early. A trailing'));
      await tester.pump();
      expect(spoken, ['This sentence starts early.']);
      expect(find.byIcon(Icons.stop), findsOneWidget);
      client.emitEvent(tokenDelta(messageId: 'm-1', delta: ' fragment', isFinal: true));
      await tester.pump();
      await tester.pump();
      expect(spoken, ['This sentence starts early.', 'A trailing fragment']);
      expect(callbacks, isEmpty);
      client.emitEvent(tokenDelta(messageId: 'm-1', delta: '', isFinal: true));
      await tester.pump();
      expect(spoken, hasLength(2));
    });
  }

  testWidgets('two mounted chat routes share one owner and never double-speak', (tester) async {
    final spoken = <String>[];
    final queue = SpeechIntentQueue(sink: (text, {abort}) async { spoken.add(text); });
    final client = FakeChatClient();
    addTearDown(client.dispose);
    client.onCall = (action, payload) => RpcReply(
      action: action, ok: true,
      data: action == 'chat.send'
          ? {'sessionId': 's1', 'messageId': 'm-1', 'accepted': true}
          : <String, dynamic>{},
    );
    client.emitStatus(DaemonConnectionState.connected);
    await tester.pumpWidget(ChatSpeechScope(
      queue: queue,
      child: MaterialApp(home: ChatScreen(client: client)),
    ));
    final context = tester.element(find.byType(ChatScreen));
    unawaited(Navigator.of(context).push<void>(MaterialPageRoute(
      builder: (_) => ChatScreen(client: client, initialSessionId: 's1'),
    )));
    await tester.pumpAndSettle();
    await tester.enterText(find.byType(TextField).last, 'hello');
    tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.send).last).onPressed!();
    await tester.pump();
    await tester.pump();
    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'Only the owning composer speaks this.', isFinal: true));
    await tester.pump();
    await tester.pump();
    expect(spoken, ['Only the owning composer speaks this.']);
  });

  testWidgets('callback-only chat retains complete-answer callback', (tester) async {
    final answers = <String>[];
    final client = await _chat(tester, onAssistantReply: answers.add);
    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'First sentence. Tail'));
    await tester.pump();
    expect(answers, isEmpty);
    client.emitEvent(tokenDelta(messageId: 'm-1', delta: '.', isFinal: true));
    await tester.pump();
    expect(answers, ['First sentence. Tail.']);
  });

  testWidgets('Stop before the first token suppresses late speech from the cancelled turn', (tester) async {
    final spoken = <String>[];
    final queue = SpeechIntentQueue(sink: (text, {abort}) async { spoken.add(text); });
    final client = await _chat(tester, queue: queue);
    tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop)).onPressed!();
    await tester.pump();
    client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'This stale sentence must stay silent.', isFinal: true));
    await tester.pump();
    expect(spoken, isEmpty);
  });

  testWidgets('new turn cannot inherit another turn fragment across queue updates', (tester) async {
    final firstSpoken = <String>[];
    final secondSpoken = <String>[];
    final first = SpeechIntentQueue(sink: (text, {abort}) async { firstSpoken.add(text); });
    final second = SpeechIntentQueue(sink: (text, {abort}) async { secondSpoken.add(text); });
    final client = FakeChatClient();
    addTearDown(client.dispose);
    Widget host(SpeechIntentQueue queue) => MaterialApp(home: ChatSpeechScope(
      queue: queue, child: ChatScreen(client: client, speechQueue: queue),
    ));
    await tester.pumpWidget(host(first));
    client.emitEvent(tokenDelta(messageId: 'old', delta: 'Never inherit this fragment'));
    await tester.pump();
    await tester.pumpWidget(host(second));
    client.emitEvent(tokenDelta(messageId: 'new', delta: 'A clean new sentence.', isFinal: true));
    await tester.pump();
    expect(firstSpoken, isEmpty);
    expect(secondSpoken, ['A clean new sentence.']);
  });

  for (final stop in [false, true]) {
    testWidgets('playing filler defers ordered streaming chunks without double speech (stop=$stop)', (tester) async {
      final playedFiller = <String>[];
      final fillerEnd = Completer<void>();
      final spoken = <String>[];
      final queue = SpeechIntentQueue(sink: (text, {abort}) async { spoken.add(text); });
      final client = await _chat(tester, queue: queue, pacing: ChatPacingPorts(
        synthesize: (text) async { playedFiller.add(text); return ([1, 2], 24000); },
        play: (pcm, rate, abort) => fillerEnd.future,
        nowMs: () => tester.binding.clock.now().millisecondsSinceEpoch,
        scheduleTimer: (duration, callback) => Timer(duration, callback),
      ));
      await tester.pump(const Duration(milliseconds: 900));
      await tester.pump();
      expect(playedFiller, ['Let me think.']);
      client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'The first answer sentence. And a trailing fragment'));
      await tester.pump();
      expect(spoken, isEmpty);
      if (stop) {
        tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop)).onPressed!();
      } else {
        client.emitEvent(tokenDelta(messageId: 'm-1', delta: '', isFinal: true));
      }
      await tester.pump();
      expect(spoken, isEmpty);
      fillerEnd.complete();
      await tester.pump();
      await tester.pump();
      expect(spoken, stop ? isEmpty : ['The first answer sentence.', 'And a trailing fragment']);
    });
  }

  for (final action in ['stop', 'error', 'cancelled', 'disconnect']) {
    testWidgets('$action resets streaming speech and aborts the queue', (tester) async {
      final gate = Completer<void>();
      final spoken = <String>[];
      AbortHandle? active;
      var deviceStops = 0;
      final queue = SpeechIntentQueue(sink: (text, {abort}) async {
        spoken.add(text);
        active = abort;
        await gate.future;
      });
      final client = await _chat(tester, queue: queue, onStop: () { deviceStops++; });
      client.emitEvent(tokenDelta(messageId: 'm-1', delta: 'A sentence playing now. Never speak this tail'));
      await tester.pump();
      expect(spoken, ['A sentence playing now.']);
      if (action == 'stop') {
        tester.widget<IconButton>(find.widgetWithIcon(IconButton, Icons.stop)).onPressed!();
      } else if (action == 'disconnect') {
        client.emitStatus(DaemonConnectionState.disconnected);
      } else {
        client.emitEvent(tokenDelta(messageId: 'm-1', delta: '', reason: action));
      }
      await tester.pump();
      expect(active!.isAborted, isTrue);
      expect(deviceStops, 1);
      gate.complete();
      if (action == 'stop' || action == 'disconnect') {
        client.emitEvent(tokenDelta(messageId: 'm-1', delta: '', isFinal: true));
      }
      await tester.pump();
      expect(spoken, ['A sentence playing now.']);
    });
  }
}
