// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:io' show Platform;

// ignore: deprecated_member_use — material_ui replacement is not a project dependency.
import 'package:material_ui/material_ui.dart';
import 'package:file_picker/file_picker.dart';
import 'package:flutter/services.dart';
import 'package:flutter_markdown_plus/flutter_markdown_plus.dart';
import 'package:intl/intl.dart';
import 'package:markdown/markdown.dart' as md;

import '../../core/async/latest_operation.dart';
import '../../daemon_client/daemon_client.dart';
import '../../daemon_client/stt_session_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/record_mic_input.dart';
import '../../speech/pcm_player.dart';
import '../../speech/speech_intent_queue.dart';
import '../../speech/tts_chunker.dart';
import '../speech/pacing_decisions.dart';
import '../speech/turn_pacing_controller.dart';
import '../sessions/sessions_screen.dart';
import '../speech/stt_session_controller.dart';
import '../speech/vad_gate.dart';
import 'chat_archetype_style.dart';
import 'chat_composer_controller.dart';
import 'chat_fence_balancer.dart';
import 'chat_message_display.dart';
import 'chat_provider_nudge.dart';
import 'chat_terminal_frame.dart';
import 'genui_surface_controller.dart';
import 'producer_suggestions.dart';

/// Injectable mic-dictation surface for the chat composer, mirroring the
/// playground's `SttSessionPorts`. Production wraps a
/// [SttSessionController] over a [RecordMicInput]; tests inject fakes so no
/// network or audio device is touched. When null (and no [micInput]
/// override), the composer builds the production controller lazily on the
/// first mic tap.
class ChatMicDictation {
  const ChatMicDictation({
    required this.start,
    required this.stop,
    required this.stateStream,
    required this.transcripts,
    required this.unavailableReason,
    required this.micActive,
    required this.micUnavailableReason,
    this.interimText,
    this.dispose,
  });

  final Future<SttSessionState> Function() start;
  final Future<void> Function() stop;
  final Stream<SttSessionState> stateStream;
  final Stream<SttTranscriptLine> transcripts;
  final String? Function() unavailableReason;
  final bool Function() micActive;
  final String? Function() micUnavailableReason;
  final String? Function()? interimText;
  final Future<void> Function()? dispose;
}

/// Injectable thinking-filler surface for the chat turn, mirroring
/// [ChatMicDictation]. Production wraps a [TurnPacingController] over the
/// daemon's `speech.synthesize` verb and a [PcmPlayer]; tests inject fakes so
/// no network or audio device is touched. When null, the composer builds the
/// production controller lazily on the first paced send.
class ChatPacingPorts {
  const ChatPacingPorts({
    required this.synthesize,
    required this.play,
    required this.nowMs,
    required this.scheduleTimer,
  });

  final FillerSynthesizer synthesize;
  final FillerPlayer play;
  final int Function() nowMs;
  final Timer Function(Duration, void Function()) scheduleTimer;
}

/// Minimal chat surface: sends `chat.send` RPCs and renders streamed
/// `token.delta` events. View state only; the daemon owns sessions.
///
/// Draft, send/stop state and `chat.cancel` live in [ChatComposerController];
/// this widget owns the transcript, the delta reconciliation by `message_id`
/// and GenUI rehydration.
/// App-owned speech surface shared by chat routes without a second event
/// listener. Explicit widget ports override this inherited production binding.
class ChatSpeechScope extends InheritedWidget {
  const ChatSpeechScope({
    super.key,
    required this.queue,
    this.onStopSpeech,
    required super.child,
  });

  final SpeechIntentQueue queue;
  final VoidCallback? onStopSpeech;

  static ChatSpeechScope? maybeOf(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ChatSpeechScope>();

  @override
  bool updateShouldNotify(ChatSpeechScope oldWidget) =>
      queue != oldWidget.queue || onStopSpeech != oldWidget.onStopSpeech;
}

class ChatScreen extends StatefulWidget {
  const ChatScreen({
    super.key,
    required this.client,
    this.initialSessionId,
    this.onOpenProviderSettings,
    this.micDictation,
    this.micInput,
    this.pacingPorts,
    this.speechQueue,
    this.onAssistantReply,
    this.onStopSpeech,
    DateTime Function()? now,
  }) : now = now ?? DateTime.now;

  /// Injected so the double-Enter window can be tested without wall-clock sleeps.
  final DateTime Function() now;

  final DaemonClient client;

  /// When opening a persisted session, its id is replayed via `chat.history`.
  final String? initialSessionId;

  /// Optional hook for the provider-setup nudge. When omitted the nudge is
  /// informational only: this surface makes no global navigation assumption.
  final VoidCallback? onOpenProviderSettings;

  /// Injected mic-dictation ports in tests; production builds a controller
  /// over [RecordMicInput] (or [micInput] when supplied) on first tap.
  final ChatMicDictation? micDictation;

  /// Capture override for tests/headless builds. Production defaults to
  /// [RecordMicInput] lazily; [NoopMicInput] stays available here for
  /// builds without a capture plugin.
  final MicInput? micInput;

  /// Injected thinking-filler ports in tests; production builds the
  /// controller over the daemon `speech.synthesize` verb lazily on the
  /// first paced send.
  final ChatPacingPorts? pacingPorts;

  /// Sentence chunks stream through this queue (or the app's inherited queue).
  /// Pacing holds chunks until a playing filler completes.
  final SpeechIntentQueue? speechQueue;

  /// Completion-only fallback for consumers without a speech queue. A shared
  /// queue takes precedence so a reply can never be spoken through both paths.
  final ValueChanged<String>? onAssistantReply;

  /// Optional callback invoked when the user presses Stop so an external
  /// speech player/runtime can halt active playback alongside [speechQueue].
  final VoidCallback? onStopSpeech;

  @override
  State<ChatScreen> createState() => ChatScreenState();
}

/// Public so the navigation shell can call [reload] when the chat tab is
/// activated. The daemon owns sessions; this only re-reads its view caches.
class ChatScreenState extends State<ChatScreen> {
  final List<_ChatMessage> _messages = <_ChatMessage>[];
  List<Map<String, dynamic>> _sessions = const <Map<String, dynamic>>[];
  List<Map<String, dynamic>> _cards = const <Map<String, dynamic>>[];
  String? _selectedCardId;

  /// Explicit persona key from the active card's `airi.rwkv.archetype`.
  /// Null (or unknown) means fail-closed neutral — never sniff message text.
  String? _cardArchetypeKey;
  Map<String, dynamic>? _pacingCardDocument;
  Map<String, dynamic>? _pacingSpeechSettings;
  TurnPacingController? _ownPacing;
  ({String providerId, String? voice, String? model})? _pacingBinding;
  PcmPlayer? _pacingPlayer;
  int? _pacingTurnStartedMs;
  bool _pacingAnswerSeen = false;
  final TtsChunker _ttsChunker = TtsChunker();
  final List<String> _pendingAnswerChunks = [];
  SpeechIntentQueue? _speechQueue;
  VoidCallback? _stopSpeech;
  String? _speechMessageId;
  bool _streamSpeechCancelled = false;
  bool _sessionPanelOpen = false;
  String? _contextError;
  bool _sessionActionBusy = false;
  String? _sessionActionStatus;
  String? _sessionActionError;
  ({String id, bool liked, bool bookmarked})? _cardMetadata;
  String? _metadataError;
  bool _metadataReadBusy = false;
  bool _metadataWriteBusy = false;
  int _metadataWriteGeneration = 0;
  bool get _metadataBusy => _metadataReadBusy || _metadataWriteBusy;
  final AiriGenUiSession _genUi = AiriGenUiSession();
  late final ChatComposerController _composer;
  String? _activeMessageId;
  final StringBuffer _deltaBuffer = StringBuffer();
  bool _assistantStreaming = false;
  String? _streamError;
  bool _historyUnavailable = false;
  Object? _historyCursor;
  int? _olderPageGeneration;
  bool get _historyLoading => _olderPageGeneration == _historyReadGeneration;
  final ScrollController _scrollController = ScrollController();
  static const double _bottomSlop = 16.0;
  // Sampled before a transcript mutation: by the time the post-frame callback
  // runs the content has grown, so geometry can no longer tell us whether the
  // user was pinned to the bottom when the append began.
  bool _isAtBottom = true;
  StreamSubscription<DaemonStatus>? _statusSub;
  void Function()? _unsubscribeEvent;
  int _contextReadGeneration = 0;
  int _archetypeReadGeneration = 0;
  int _historyReadGeneration = 0;
  late final LatestOperation<({String id, bool liked, bool bookmarked})>
  _metadataOperation =
      LatestOperation<({String id, bool liked, bool bookmarked})>();
  bool _wasConnected = false;
  _EmotionCue? _cue;
  final Map<String, int> _cueSeqByActor = <String, int>{};
  // Bus ordering per message, used to drop replayed/out-of-order token frames
  // after a reconnect. The daemon re-publishes on the same event topic.
  final Map<String, int> _lastTokenSeq = <String, int>{};
  final Map<String, int> _lastTokenIndex = <String, int>{};
  final Set<String> _finalizedMessageIds = <String>{};
  // Dedup only needs replay depth, not session history: prune the oldest
  // finalized turn once the window is exceeded.
  final List<String> _finalizedMessageOrder = <String>[];
  // Wall-clock of the first plain Enter in double-enter mode. Reset on send so
  // a later single Enter cannot inherit the previous turn's timestamp.
  int _lastComposerEnterMs = 0;

  // Producer v1 suggestion panel state. `_producerGeneration` invalidates
  // in-flight requests on dismiss/send/session switch so a late completion
  // can never resurrect a cleared panel. The suggest double-Enter timestamp
  // mirrors the Vue `lastSuggestEnterAt` and is reset whenever a send starts.
  int _producerGeneration = 0;
  int _lastSuggestEnterMs = 0;
  List<ProducerChoice> _producerChoices = const <ProducerChoice>[];
  bool _producerLoading = false;
  String? _producerError;
  String? _producerLastGuidance;

  bool get _producerPanelVisible =>
      _producerLoading || _producerError != null || _producerChoices.isNotEmpty;

  /// Clear the panel and invalidate any in-flight request. Callers that
  /// already hold a `setState` mutate the fields directly instead.
  void _clearProducerPanel() {
    _producerGeneration++;
    _producerChoices = const <ProducerChoice>[];
    _producerLoading = false;
    _producerError = null;
    _producerLastGuidance = null;
  }

  void _dismissProducer() {
    if (!mounted) return;
    setState(_clearProducerPanel);
  }

  /// Oldest-first user/assistant transcript entries for the producer plain
  /// prompt. The open streaming assistant bubble is included like any other
  /// assistant turn; generation is disabled while sending, so it cannot
  /// break a request in flight.
  List<ProducerHistoryEntry> _producerHistory() => _messages
      .map(
        (message) => ProducerHistoryEntry(
          role: message.isUser ? 'user' : 'assistant',
          text: message.text,
        ),
      )
      .toList(growable: false);

  /// Start (or retry) a producer generation.
  ///
  /// [guidance] is the draft snapshot used as the "suggestions that feel
  /// like" guidance; when null the draft is used as-is. The draft is left
  /// untouched while the request is in flight and cleared on success only
  /// when it was the non-empty guidance source and still matches the
  /// snapshot. Duplicate triggers while loading are ignored.
  Future<void> _generateProducerSuggestions({String? guidance}) async {
    if (!mounted || _producerLoading || _composer.isComposing) return;
    final effectiveGuidance = guidance ?? _composer.input.text;
    final generation = ++_producerGeneration;
    final sessionAtStart = _composer.sessionId;
    setState(() {
      _producerLoading = true;
      _producerError = null;
      _producerChoices = const <ProducerChoice>[];
      _producerLastGuidance = effectiveGuidance;
    });
    try {
      final choices = await generateProducerSuggestions(
        client: widget.client,
        history: _producerHistory(),
        guidance: effectiveGuidance.trim().isEmpty ? null : effectiveGuidance,
      );
      if (!mounted ||
          generation != _producerGeneration ||
          _composer.sessionId != sessionAtStart) {
        return;
      }
      setState(() {
        _producerLoading = false;
        _producerError = null;
        _producerChoices = choices;
      });
      // Clear the draft only when it still holds the exact guidance that
      // was sent. A retry reuses the last guidance, so an edited draft
      // (which no longer equals that guidance) must survive; typed-over
      // text during the request likewise no longer matches.
      if (effectiveGuidance.trim().isNotEmpty &&
          _composer.input.text == effectiveGuidance) {
        _composer.input.clear();
      }
    } on Object {
      if (!mounted ||
          generation != _producerGeneration ||
          _composer.sessionId != sessionAtStart) {
        return;
      }
      setState(() {
        _producerLoading = false;
        _producerError = producerErrorMessage;
        _producerChoices = const <ProducerChoice>[];
      });
    }
  }

  /// Wand button: dismiss a visible panel (invalidating any in-flight
  /// request), otherwise start generation from the current draft (empty
  /// draft generates without guidance). Blocked while a turn is composing;
  /// while loading the panel's Dismiss button and this button both dismiss.
  void _onProducerButton() {
    if (_producerPanelVisible) {
      _dismissProducer();
      return;
    }
    if (_composer.isComposing) return;
    unawaited(_generateProducerSuggestions());
  }

  /// Tap a suggestion: load it into the composer draft. Never auto-sends;
  /// the panel stays up so the user can switch choices until send/dismiss.
  void _applyProducerChoice(ProducerChoice choice) {
    _composer.input.value = TextEditingValue(
      text: choice.message,
      selection: TextSelection.collapsed(offset: choice.message.length),
    );
  }

  // Mic dictation (toggle button, `WhisperComposerBar` semantics): interim
  // transcripts preview inside the draft, finals commit into the draft, and
  // nothing auto-sends — the user edits and presses Send. The baseline is
  // the typed draft snapshot at start, mirroring TS `resetDictationBuffers`.
  ChatMicDictation? _ownMicDictation;
  SttSessionController? _ownSttController;
  StreamSubscription<SttSessionState>? _micStateSub;
  StreamSubscription<SttTranscriptLine>? _micTranscriptSub;
  bool _micListening = false;
  bool _micBusy = false;
  String? _micError;
  String _dictationBaseline = '';
  String _dictationCommitted = '';
  String _dictationInterim = '';

  /// Production dictation surface, built lazily on the first mic tap so a
  /// screen that never dictates never touches the capture plugin. Tests
  /// inject [ChatScreen.micDictation] or a fake [ChatScreen.micInput].
  ChatMicDictation get _micDictation {
    final injected = widget.micDictation;
    if (injected != null) return injected;
    final existing = _ownMicDictation;
    if (existing != null) return existing;
    final controller = _ownSttController = SttSessionController(
      client: SttSessionClient(client: widget.client),
      mic: widget.micInput ?? RecordMicInput(),
    );
    return _ownMicDictation = ChatMicDictation(
      start: controller.start,
      stop: controller.stop,
      stateStream: controller.stateStream,
      transcripts: controller.transcripts,
      unavailableReason: () => controller.unavailableReason,
      micActive: () => controller.micActive,
      micUnavailableReason: () => controller.micUnavailableReason,
      interimText: () => controller.interimText,
      dispose: controller.dispose,
    );
  }

  /// Apply the persisted hearing VAD settings (`settings/hearing`:
  /// `vadThreshold` + `detectionMode`) to the owned controller before a
  /// dictation start, so silence is gated client-side. Fail-soft: any read
  /// error leaves the gate disabled (pass-through), never blocks dictation.
  Future<void> _applyVadSettings() async {
    final controller = _ownSttController;
    if (controller == null) return;
    try {
      final hearing = await widget.client.settingsGet('hearing');
      controller.setVadGate(VadGate.fromSettings(hearing));
    } on Object {
      controller.setVadGate(VadGate.disabled());
    }
  }

  /// Join dictated text the way the TS composer does
  /// (`appendDraftText` in composer-draft-bridge.ts): trim the addition,
  /// single-space join, empty addition is a no-op.
  static String _appendDictationText(String current, String text) {
    final addition = text.trim();
    if (addition.isEmpty) return current;
    final base = current.trimRight();
    return base.isEmpty ? addition : '$base $addition';
  }

  void _updateDictationDraft() {
    final text = _appendDictationText(
      _appendDictationText(_dictationBaseline, _dictationCommitted),
      _dictationInterim,
    );
    _composer.input.value = TextEditingValue(
      text: text,
      selection: TextSelection.collapsed(offset: text.length),
    );
  }

  /// Toggle dictation (`WhisperComposerBar.handleVoiceClick` dictation
  /// branch): the mic button is both start and stop. Fail-soft: errors land
  /// in [_micError], never throw into the frame loop.
  Future<void> _toggleMic() async {
    if (_micBusy) return;
    if (_micListening) {
      await _stopMicDictation();
      return;
    }
    _micBusy = true;
    _dictationBaseline = _composer.input.text.trim();
    _dictationCommitted = '';
    _dictationInterim = '';
    if (mounted) setState(() => _micError = null);
    // Subscribe here, not in initState: accessing [_micDictation] builds the
    // production controller (and its capture plugin), which must stay lazy
    // until the first tap. Subscribed once; cancelled in dispose.
    _micStateSub ??= _micDictation.stateStream.listen(_onMicState);
    _micTranscriptSub ??= _micDictation.transcripts.listen(_onMicTranscript);
    await _applyVadSettings();
    try {
      final state = await _micDictation.start();
      if (!mounted) return;
      if (state == SttSessionState.connected) {
        setState(() {
          _micListening = true;
          _micBusy = false;
        });
        _surfaceMicReasonIfAny();
      } else {
        setState(() {
          _micListening = false;
          _micBusy = false;
          _micError =
              _micDictation.unavailableReason() ??
              _micDictation.micUnavailableReason() ??
              'Microphone unavailable.';
        });
      }
    } on Object catch (e) {
      if (!mounted) return;
      setState(() {
        _micListening = false;
        _micBusy = false;
        _micError = 'Microphone unavailable: $e';
      });
    }
  }

  Future<void> _stopMicDictation() async {
    if (_micBusy && !_micListening) return;
    _micBusy = true;
    // Commit whatever interim is on screen before the session closes, so a
    // trailing partial is not lost with the teardown.
    if (_dictationInterim.trim().isNotEmpty) {
      _dictationCommitted = _appendDictationText(
        _dictationCommitted,
        _dictationInterim,
      );
      _dictationInterim = '';
    }
    _updateDictationDraft();
    try {
      await _micDictation.stop();
    } on Object {
      // Fail-soft: local listening state still lands off below.
    }
    if (!mounted) return;
    setState(() {
      _micListening = false;
      _micBusy = false;
    });
    _dictationBaseline = '';
    _dictationCommitted = '';
    _dictationInterim = '';
  }

  void _onMicState(SttSessionState state) {
    if (!mounted) return;
    if (state == SttSessionState.unavailable) {
      setState(() {
        _micListening = false;
        _micBusy = false;
        _micError =
            _micDictation.unavailableReason() ??
            _micDictation.micUnavailableReason() ??
            'Microphone unavailable.';
      });
      return;
    }
    if (state == SttSessionState.closed && _micListening) {
      setState(() {
        _micListening = false;
        _micBusy = false;
      });
    }
  }

  void _onMicTranscript(SttTranscriptLine line) {
    if (!mounted || !_micListening) return;
    switch (line.kind) {
      case SttTranscriptKind.interim:
        _dictationInterim = line.text.trim();
        _updateDictationDraft();
      case SttTranscriptKind.finalLine:
        _dictationCommitted = _appendDictationText(
          _dictationCommitted,
          line.text,
        );
        _dictationInterim = '';
        _updateDictationDraft();
      case SttTranscriptKind.error:
        setState(() => _micError = line.text);
        unawaited(_stopMicDictation());
    }
  }

  /// Permission denial surfaces only after connect (capture starts on the
  /// connected transition), as composer status text.
  void _surfaceMicReasonIfAny() {
    final reason = _micDictation.micUnavailableReason();
    if (reason == null || !mounted) return;
    setState(() => _micError = reason);
  }

  /// Session the composer currently targets. The shell reads this to bind
  /// stage captions to the active chat session; null means no session yet.
  String? get activeSessionId => _composer.sessionId;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final scope = ChatSpeechScope.maybeOf(context);
    _speechQueue = widget.speechQueue ?? scope?.queue;
    _stopSpeech = widget.onStopSpeech ?? scope?.onStopSpeech;
  }

  @override
  void initState() {
    super.initState();
    _scrollController.addListener(_onScroll);
    _composer = ChatComposerController(
      client: widget.client,
      sessionId: widget.initialSessionId,
      onMessageCommitted: (text) {
        if (mounted) {
          final pinned = _isAtBottom;
          _followBottomIfPinned(pinned);
          setState(() => _messages.add(_ChatMessage.user(text)));
          _startPacingTurn();
        }
      },
    );
    _composer.onEarlyFrame = _applyBufferedFrame;
    _unsubscribeEvent = widget.client.onEvent(_onEvent);
    _wasConnected = widget.client.snapshot.isConnected;
    if (_wasConnected) _requestEmotionEvents();
    // Only a real disconnect -> connected transition counts. The open turn
    // survives a reconnect (same message_id), so it is reconciled against
    // daemon history rather than reset: the terminal frame may have been lost
    // while offline even though the daemon completed the turn.
    _statusSub = widget.client.statusStream.listen((status) {
      final connected = status.state == DaemonConnectionState.connected;
      if (!connected && _wasConnected) _cancelStreamingSpeech();
      final regainedConnection = connected && !_wasConnected;
      _wasConnected = connected;
      if (regainedConnection) {
        unawaited(
          widget.client.resubscribeTopics(<String>[
            EventTopic.emotionTag.wireName,
          ]),
        );
        unawaited(_reconcileReconnectedTurn());
      }
    });
    final initial = widget.initialSessionId;
    if (initial != null && initial.isNotEmpty) {
      unawaited(_loadHistory());
    }
    unawaited(_loadContext());
    unawaited(_composer.loadContextSettings());
  }

  @override
  void dispose() {
    _statusSub?.cancel();
    _unsubscribeEvent?.call();
    unawaited(widget.client.releaseTopic(EventTopic.emotionTag.wireName));
    _cancelStreamingSpeech();
    _composer.dispose();
    _ownPacing?.dispose();
    unawaited(_pacingPlayer?.dispose());
    _micStateSub?.cancel();
    _micTranscriptSub?.cancel();
    // Only dispose a surface that was actually used: reading [_micDictation]
    // here would build the production controller just to tear it down.
    (widget.micDictation ?? _ownMicDictation)?.dispose?.call();
    _genUi.dispose();
    _metadataOperation.dispose();
    _scrollController.removeListener(_onScroll);
    _scrollController.dispose();
    super.dispose();
  }

  void _onScroll() {
    if (!_scrollController.hasClients) return;
    final p = _scrollController.position;
    _isAtBottom =
        p.pixels + p.viewportDimension >= p.maxScrollExtent - _bottomSlop;
  }

  /// Follow new content only when the user was pinned to the bottom when the
  /// append/finish began. [pinned] is sampled before the rebuild; re-deriving
  /// it from geometry here would see the already-grown content. Recheck the
  /// listener-driven flag instead: a scroll delivered before this callback
  /// clears it and cancels the follow.
  void _followBottomIfPinned(bool pinned) {
    if (!pinned) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || !_scrollController.hasClients) return;
      if (!_isAtBottom || !pinned) return;
      _scrollController.jumpTo(_scrollController.position.maxScrollExtent);
    });
  }

  /// Best-effort refcounted topic opt-in on the authenticated socket. A daemon
  /// without event support must not break the chat surface.
  void _requestEmotionEvents() {
    unawaited(widget.client.acquireTopic(EventTopic.emotionTag.wireName));
  }

  void _onEvent(GatewayEventFrame event) {
    if (event.topic == EventTopic.settingsChanged) {
      _reloadOnSettingsChanged(event);
      return;
    }
    if (event.topic == EventTopic.emotionTag) {
      final cue = _decodeEmotionCue(event.data);
      if (cue == null || !mounted) return;
      // Only the selected character's cues drive the chat badge. Daemon cues
      // without an explicit actor (`""` or `"default"`) apply to the active
      // character; cues addressed to a different specific card id are ignored.
      final selected = _selectedCardId;
      if (selected != null &&
          selected.isNotEmpty &&
          cue.actorId.isNotEmpty &&
          cue.actorId != 'default' &&
          cue.actorId != selected) {
        return;
      }
      // Per-actor monotonic sequence: ignore replays/out-of-order cues even
      // when another actor's cue happened to arrive later.
      final seq = cue.seq;
      if (seq != null) {
        final last = _cueSeqByActor[cue.actorId];
        if (last != null && seq <= last) return;
        _cueSeqByActor[cue.actorId] = seq;
      }
      setState(() => _cue = cue);
      return;
    }
    if (event.topic != EventTopic.tokenDelta) return;
    final data = event.data;
    final sid = data['session_id'] as String? ?? '';
    if (_composer.sessionId != null &&
        sid.isNotEmpty &&
        sid != _composer.sessionId) {
      return;
    }
    // The chat.send ack can arrive after the first delta; remember the session
    // from the stream so a Stop press cancels the right turn.
    if (_composer.sessionId == null && sid.isNotEmpty) {
      _composer.sessionId = sid;
    }
    final mid = data['message_id'] as String? ?? '';
    // The publisher treats cancelled/error as terminal even on a non-final
    // frame (events.rs:376-378), so the composer must unlock there too.
    final terminal = isTerminalTokenFrame(data);
    if (!mounted) return;

    // Only the owning send's ack binds a turn id. Deltas and terminal frames
    // never bind, so a stale delta cannot pin its dead id onto a newer turn.
    // Any frame with a real id that beat the ack is buffered and replayed once
    // the owning ack binds; empty-id frames are never buffered. Dedup runs at
    // apply time (live or replay) so a pre-ack frame cannot advance the state
    // that would drop its own replay.
    if (_composer.isComposing &&
        mid.isNotEmpty &&
        !_composer.isActiveTurn(mid)) {
      _composer.bufferEarlyFrame(mid, data);
      return;
    }
    // An empty-mid terminal is the daemon's session-level cancel echo
    // (gateway chat.cancel handler publishes message_id ""). It carries no
    // turn identity, so it can never be attributed to the streaming turn:
    // applying it here would discard that turn's live bubble. Drop it while
    // composing; stopGeneration already released the lock on its ack, and a
    // real final for the owning turn arrives with its bound id.
    if (_composer.isComposing && mid.isEmpty && terminal) return;
    if (!_acceptTokenFrame(mid, data, terminal)) return;

    final delta = data['delta'] as String? ?? '';
    final reason = data['reason'];
    // A missing reason means `complete` on older daemons. Cancelled/error
    // turns must not be displayed, parsed or spoken (mirrors main.dart).
    final failedTurn = terminal && reason != null && reason != 'complete';
    final errorTurn = terminal && reason == 'error';
    _applyTokenFrame(
      mid: mid,
      delta: delta,
      terminal: terminal,
      failedTurn: failedTurn,
      errorTurn: errorTurn,
    );
  }

  /// Monotonic per-turn gate shared by the live and the buffered token sink.
  /// Returns false when [data] is a replay/stale frame; only accepted frames
  /// advance the dedup state. Frames without seq/index (older daemons/fakes)
  /// bypass dedup.
  bool _acceptTokenFrame(
    String mid,
    Map<String, dynamic> data,
    bool terminal, {
    bool replayed = false,
  }) {
    // A reconnect can replay a whole turn. Drop stale/duplicate frames so a
    // delta never doubles visible text and a replayed final cannot close a
    // newer turn. A turn closed by history reconciliation is finalized too: a
    // late delta for it must not open a second bubble with partial text.
    if (mid.isNotEmpty && _finalizedMessageIds.contains(mid)) return false;
    final rawSeq = data['seq'];
    final rawIndex = data['index'];
    final seq = rawSeq is int ? rawSeq : null;
    final index = rawIndex is int ? rawIndex : null;
    final lastSeq = _lastTokenSeq[mid];
    final lastIndex = _lastTokenIndex[mid];
    // A buffered terminal keeps its original (possibly lower) bus seq; it is
    // the only final for the turn and must still release Stop. A LIVE terminal
    // stays seq-guarded so a stale final cannot close an active turn early.
    final replayFinal = terminal && replayed;
    if (!replayFinal && seq != null && lastSeq != null && seq <= lastSeq) {
      return false;
    }
    // Terminal frames may carry index 0 (or the next index) after higher
    // token indices, so the per-turn index check applies to deltas only.
    if (!terminal && index != null && lastIndex != null && index <= lastIndex) {
      return false;
    }
    // Never walk the monotonic state backwards for an exempted replay.
    if (seq != null && (lastSeq == null || seq > lastSeq)) {
      _lastTokenSeq[mid] = seq;
    }
    if (index != null) _lastTokenIndex[mid] = index;
    // Finalization happens only in _applyTokenFrame, once the frame is
    // attributed. Marking an unattributed terminal here would let a frame that
    // beat its ack (or a stale frame) permanently dedup the real one away.
    return true;
  }

  /// Apply an attributed token frame to the transcript and Stop lock.
  void _applyTokenFrame({
    required String mid,
    required String delta,
    required bool terminal,
    required bool failedTurn,
    bool errorTurn = false,
  }) {
    if (!mounted) return;
    if (failedTurn) {
      _cancelStreamingSpeech();
    } else {
      _notePacingToken(delta, terminal);
      _streamSpeech(mid, delta, terminal);
    }
    // Exactly once, and only for an attributed terminal: an early or stale
    // terminal must not finalize an id before its frame has been applied.
    if (terminal && mid.isNotEmpty) _rememberFinalizedMessage(mid);
    final newTurn =
        mid.isNotEmpty && _activeMessageId != null && _activeMessageId != mid;
    final firstTurn = !_assistantStreaming;
    final pinned = _isAtBottom;
    if (firstTurn || newTurn || terminal) _followBottomIfPinned(pinned);
    setState(() {
      // _messages.last is the open assistant bubble (the chat.send ack never
      // appends a message), so the delta text is written there.
      if (firstTurn || newTurn) {
        _messages.add(_ChatMessage.assistant(''));
        _deltaBuffer.clear();
        _assistantStreaming = true;
        _streamError = null;
      }
      if (mid.isNotEmpty) _activeMessageId = mid;
      if (delta.isNotEmpty) {
        _deltaBuffer.write(delta);
        final idx = _messages.length - 1;
        if (idx >= 0) {
          final last = _messages[idx];
          _messages[idx] = last.copyWith(text: _deltaBuffer.toString());
        }
      }
      if (terminal) {
        _assistantStreaming = false;
        _activeMessageId = null;
        _deltaBuffer.clear();
        if (failedTurn) {
          // Discard the failed turn's partial text and GenUI surfaces. The
          // user's own bubble is never touched.
          final idx = _lastAssistantIndex();
          if (idx != null) _messages.removeAt(idx);
        }
        _streamError = errorTurn
            ? 'Chat response failed. Please try again.'
            : null;
      }
    });
    if (terminal) {
      // Attributed above: an empty id never reaches here, and a stale final
      // was dropped before mutating anything.
      _composer.finishTurn(turnId: mid);
      if (!failedTurn) {
        if (_speechQueue == null && !_streamSpeechCancelled) {
          final index = _lastAssistantIndex();
          final text = index == null ? '' : _messages[index].text.trim();
          if (text.isNotEmpty) widget.onAssistantReply?.call(text);
        }
        _finishGenUiTurn();
      }
    }
  }

  /// Replay a frame that arrived before its ack bound the turn. The composer
  /// buffers only real-id frames and filters by bound mid; terminals are
  /// replayed with their original flags so they still release the Stop lock.
  void _applyBufferedFrame(Map<String, dynamic> data) {
    if (!mounted) return;
    final mid = data['message_id'] as String? ?? '';
    final terminal = isTerminalTokenFrame(data);
    if (!_composer.isActiveTurn(mid)) return;
    // Replay goes through the same gate as a live frame, so a reconnect replay
    // cannot double text or finalize an already-finalized turn twice. Its
    // terminal is seq-exempt (it is the turn's only final).
    if (!_acceptTokenFrame(mid, data, terminal, replayed: true)) return;
    final delta = data['delta'] as String? ?? '';
    final reason = data['reason'];
    final failedTurn = terminal && reason != null && reason != 'complete';
    final errorTurn = terminal && reason == 'error';
    _applyTokenFrame(
      mid: mid,
      delta: delta,
      terminal: terminal,
      failedTurn: failedTurn,
      errorTurn: errorTurn,
    );
  }

  /// The event carries no values, only the changed section. Re-read the caches
  /// that section feeds; unrelated sections are none of this screen's business.
  void _reloadOnSettingsChanged(GatewayEventFrame event) {
    if (!mounted) return;
    final section = event.data['section'];
    if (section is! String) return;
    switch (section) {
      case 'cards':
        unawaited(reload());
      case 'chat':
      case 'chat-provider':
        unawaited(_composer.loadContextSettings());
      case 'speech':
        unawaited(_loadPacingSpeechSettings());
    }
  }

  /// Re-read daemon-owned context and the open session's transcript. Called on
  /// chat-tab activation and on a relevant `settings.changed`; every read is
  /// generation-guarded so an older reply cannot overwrite a newer one.
  Future<void> reload() async {
    if (!mounted) return;
    // A streamed turn owns the last bubble; replaying history mid-turn would
    // overwrite it with already-persisted turns. Context is safe to refresh.
    if (_assistantStreaming) {
      await _loadContext();
      return;
    }
    await Future.wait<void>(<Future<void>>[_loadContext(), _loadHistory()]);
  }

  /// A lost terminal frame leaves Stop latched and a partial assistant bubble
  /// open although the daemon already persisted the completed turn. Re-read
  /// history once on reconnect and close the turn only when the page confirms
  /// the just-sent user turn now has a full assistant reply. This repairs view
  /// state only: message ids and the streaming contract stay daemon-owned.
  Future<void> _reconcileReconnectedTurn() async {
    final sid = _composer.sessionId;
    if (sid == null || sid.isEmpty) return;
    final startedStreaming = _assistantStreaming;
    final startedMid = _activeMessageId;
    final startedComposing = _composer.isComposing;
    final startedCount = _messages.length;
    if (!startedStreaming && !startedComposing) return;
    final sentText = _lastUserText();
    if (sentText == null || sentText.trim().isEmpty) return;

    final generation = ++_historyReadGeneration;
    ListPage<Map<String, dynamic>> page;
    try {
      page = await widget.client.chatHistoryPage(sid);
    } on Object {
      return; // An unreadable history says nothing about a live turn.
    }
    if (!mounted) return;
    final unchanged = _transcriptUnchanged(
      generation: generation,
      sid: sid,
      streaming: startedStreaming,
      mid: startedMid,
      composing: startedComposing,
      messageCount: startedCount,
    );
    final turns = page.items;
    // Pair by row order, not content: an older identical user turn must not
    // answer the current one. Rows are oldest-first within the newest page.
    final userIndex = _lastHistoryUserIndex(turns);
    if (userIndex < 0 || turns[userIndex]['content'] != sentText) return;
    final persisted = _assistantAfter(turns, userIndex);
    final content = persisted?['content'];
    if (content is! String || content.trim().isEmpty) return;
    final historyId = persisted!['id'];
    final hasHistoryId = historyId is String && historyId.isNotEmpty;

    // A replayed terminal can land mid-read: its empty delta either opens a
    // blank bubble or leaves an existing partial one open. Fill that bubble
    // with the persisted reply instead of appending a second one.
    final openIndex = _lastAssistantIndex() ?? -1;
    if (!unchanged) {
      final isLastAssistant =
          openIndex >= 0 && openIndex == _messages.length - 1;
      final blankReplay =
          _messages.length == startedCount + 1 &&
          isLastAssistant &&
          _messages[openIndex].text.isEmpty;
      // Partial text was already on screen: the terminal adds no bubble.
      final partialReplay =
          _messages.length == startedCount &&
          isLastAssistant &&
          hasHistoryId &&
          historyId == startedMid &&
          _finalizedMessageIds.contains(historyId) &&
          _messages[openIndex].text.trim().isNotEmpty;
      final replayIsThisTurn =
          !hasHistoryId || _finalizedMessageIds.contains(historyId);
      if (!_readStillCurrent(generation, sid) ||
          _assistantStreaming ||
          _composer.isComposing ||
          !(blankReplay || partialReplay) ||
          !replayIsThisTurn) {
        return;
      }
    }

    final mid = _activeMessageId;
    if (mid != null && mid.isNotEmpty && !_finalizedMessageIds.contains(mid)) {
      _rememberFinalizedMessage(mid);
    }
    // The history row carries the same id as token.delta, so a late replay of
    // this turn is dropped by the finalized-id check before it opens a bubble.
    if (hasHistoryId && !_finalizedMessageIds.contains(historyId)) {
      _rememberFinalizedMessage(historyId);
    }
    final pinned = _isAtBottom;
    _followBottomIfPinned(pinned);
    setState(() {
      if (!unchanged || (startedStreaming && openIndex >= 0)) {
        // Replace the partial (or replay-opened blank) bubble in place.
        _messages[openIndex] = _messages[openIndex].copyWith(text: content);
      } else {
        _messages.add(_ChatMessage.assistant(content));
      }
      _assistantStreaming = false;
      _activeMessageId = null;
      _deltaBuffer.clear();
    });
    _composer.finishTurn();
    // GenUI rehydration is the same background parse a live final uses.
    unawaited(_finishGenUiTurn());
  }

  /// Last user bubble: the text the in-flight turn was sent with.
  String? _lastUserText() {
    for (var i = _messages.length - 1; i >= 0; i--) {
      if (_messages[i].isUser) return _messages[i].text;
    }
    return null;
  }

  /// Newest user row in a history page (rows are oldest-first).
  int _lastHistoryUserIndex(List<Map<String, dynamic>> turns) {
    for (var i = turns.length - 1; i >= 0; i--) {
      if (turns[i]['role'] == 'user') return i;
    }
    return -1;
  }

  /// Assistant row strictly after [userIndex]: only that can answer the turn.
  Map<String, dynamic>? _assistantAfter(
    List<Map<String, dynamic>> turns,
    int userIndex,
  ) {
    Map<String, dynamic>? newest;
    int newestAt = -1;
    for (var i = userIndex + 1; i < turns.length; i++) {
      final turn = turns[i];
      if (turn['role'] != 'assistant') continue;
      final raw = turn['createdAt'];
      final at = raw is int ? raw : -1;
      if (at >= newestAt) {
        newest = turn;
        newestAt = at;
      }
    }
    return newest;
  }

  void _rememberFinalizedMessage(String mid) {
    _finalizedMessageIds.add(mid);
    _finalizedMessageOrder.add(mid);
    if (_finalizedMessageOrder.length > 200) {
      final oldest = _finalizedMessageOrder.removeAt(0);
      _finalizedMessageIds.remove(oldest);
      _lastTokenSeq.remove(oldest);
      _lastTokenIndex.remove(oldest);
    }
  }

  /// Parse the fully accumulated turn once: GenUI handles split JSON tokens.
  Future<void> _finishGenUiTurn() async {
    final index = _lastAssistantIndex() ?? -1;
    if (index < 0 || _messages[index].isUser) return;
    final target = _messages[index];
    final output = target.text;
    if (output.isEmpty || target.surfaceIds.isNotEmpty || target.genUiFailed) {
      return;
    }
    // A reload or session switch can replace the transcript while the parse
    // is in flight. Both bump _historyReadGeneration; the session check also
    // catches a switch that did not need a history read.
    final generation = _historyReadGeneration;
    final sid = _composer.sessionId;
    final turn = await _parseGenUi(output);
    if (!_readStillCurrent(generation, sid) ||
        index >= _messages.length ||
        _messages.last.isUser ||
        _messages[index].text != output) {
      return;
    }
    setState(() {
      _messages[index] = target.copyWith(
        text: turn.text,
        surfaceIds: turn.surfaceIds,
        genUiFailed: turn.failed,
      );
    });
  }

  /// Decode `emotion.tag` defensively: only a well-typed tag/kind/intensity
  /// becomes a cue. `motion`/`vfx` stay cues but are never facial emotions.
  static _EmotionCue? _decodeEmotionCue(Map<String, dynamic> data) {
    final rawTag = data['tag'];
    final rawKind = data['kind'];
    final rawIntensity = data['intensity'];
    if (rawTag is! String || rawTag.trim().isEmpty) return null;
    if (rawKind is! String ||
        !const <String>{'emotion', 'motion', 'vfx'}.contains(rawKind)) {
      return null;
    }
    if (rawIntensity is! num || !rawIntensity.isFinite) return null;
    final rawActor = data['actor_id'];
    final rawSeq = data['seq'];
    final rawTs = data['ts_ms'];
    return _EmotionCue(
      tag: rawTag,
      kind: rawKind,
      intensity: rawIntensity.toDouble().clamp(0.0, 1.0),
      actorId: rawActor is String ? rawActor : '',
      seq: rawSeq is int ? rawSeq : null,
      tsMs: rawTs is int ? rawTs : null,
    );
  }

  /// Thinking-filler pacing (T3-5b :62-C): the composer owns send/stop; this
  /// widget owns the token lifecycle the pure pacing core drives off.
  TurnPacingController? get _pacing {
    final injected = widget.pacingPorts;
    if (injected != null) {
      return _ownPacing ??= TurnPacingController(
        synthesize: injected.synthesize,
        play: injected.play,
        nowMs: injected.nowMs,
        scheduleTimer: injected.scheduleTimer,
      );
    }
    // Production synthesizer is provider-bound. It is built only from the
    // parsed speech settings at the first paced send (`_bindPacing`), never
    // here: this getter only hands the injected controller to the loaded
    // turn start, which always binds first.
    return _ownPacing;
  }

  /// Bind (or rebind) the production controller to the configured speech
  /// provider for this send. The parsed provider comes from the same
  /// `settings/speech` shape `parsePacingConfig` reads (`activeProvider`,
  /// `voice`, `activeModel`), so a provider change (reloaded on
  /// `settings.changed` for `speech`) takes effect on the next paced send:
  /// the stale controller is cancelled and disposed before replacement.
  /// Null provider returns null and leaves pacing gated exactly as before;
  /// injected test ports never reach here.
  TurnPacingController? _bindPacing(ParsedPacingConfig parsed) {
    if (widget.pacingPorts != null) return _pacing;
    final providerId = parsed.providerId;
    if (providerId == null) return null;
    final binding = (
      providerId: providerId,
      voice: parsed.voice,
      model: parsed.model,
    );
    if (_pacingBinding == binding && _ownPacing != null) return _ownPacing;
    _ownPacing?.cancelTurn();
    _ownPacing?.dispose();
    unawaited(_pacingPlayer?.dispose());
    _pacingBinding = binding;
    // Headless tests have no audio plugin: a no-op FillerPlayer keeps the
    // production bind path (synth -> play -> settle) intact without
    // touching platform channels and without leaving the abort watcher
    // pending (its play future never settles headless).
    final player = _pacingPlayer =
        Platform.environment.containsKey('FLUTTER_TEST')
        ? null
        : PcmPlayer();
    final FillerPlayer play = player == null
        ? (pcm16, sampleRate, abort) async {}
        : pcmFillerPlayer(player);
    return _ownPacing = TurnPacingController(
      synthesize: daemonFillerSynthesizer(
        widget.client.speechSynthesize,
        providerId,
        parsed.voice,
        parsed.model,
      ),
      play: play,
    );
  }

  Future<void> _startPacingTurn() async {
    if (!mounted) return;
    _pacingAnswerSeen = false;
    _streamSpeechCancelled = false;
    _ownPacing?.cancelTurn(releaseAnswer: false);
    _ttsChunker.reset();
    _pendingAnswerChunks.clear();
    _speechMessageId = null;
    _pacingTurnStartedMs = widget.now().millisecondsSinceEpoch;
    if (_pacingCardDocument == null && _selectedCardId != null) {
      await _loadPacingCardDocument(_selectedCardId);
    }
    if (_pacingSpeechSettings == null) {
      await _loadPacingSpeechSettings();
    }
    if (!mounted || _pacingAnswerSeen) return;
    final parsed = parsePacingConfig(
      _pacingCardDocument,
      _pacingSpeechSettings,
    );
    _startPacingTurnLoaded(parsed);
  }

  void _startPacingTurnLoaded(ParsedPacingConfig parsed) {
    if (parsed.providerId == null) {
      // No active speech provider: pacing stays gated off honestly
      // instead of arming a turn that cannot speak.
      _ownPacing?.cancelTurn();
      return;
    }
    final controller = _bindPacing(parsed);
    if (controller == null) {
      _ownPacing?.cancelTurn();
      return;
    }
    _ttftRing ??= TtftWindow();
    controller.startTurn(
      policy: parsed.policy,
      ttft: _ttftRing!,
      providerId: parsed.providerId,
      voice: parsed.voice,
      onAnswerReady: _releasePendingAnswer,
    );
  }

  TtftWindow? _ttftRing;

  void _notePacingToken(String delta, bool terminal) {
    final pacing = _ownPacing;
    if (terminal) {
      _pacingAnswerSeen = true;
      pacing?.onAssistantEnd();
      return;
    }
    if (delta.trim().isEmpty || _pacingAnswerSeen) return;
    _pacingAnswerSeen = true;
    final started = _pacingTurnStartedMs;
    if (started != null) {
      pacing?.recordTtft(
        (widget.now().millisecondsSinceEpoch - started).toDouble(),
      );
    }
    pacing?.onAnswer();
  }

  void _releasePendingAnswer() {
    for (final text in _pendingAnswerChunks) {
      _speechQueue?.openIntent(text: text);
    }
    _pendingAnswerChunks.clear();
  }

  void _streamSpeech(String mid, String delta, bool terminal) {
    if (_speechQueue == null || _streamSpeechCancelled) return;
    // Several chat routes can stay mounted under the app-wide runtime. Only
    // the composer whose ack owns this turn may feed that inherited queue.
    // Explicit ports retain their standalone event-consumer behavior.
    if (widget.speechQueue == null && !_composer.isActiveTurn(mid)) return;
    if (_speechMessageId != null && _speechMessageId != mid) {
      _ttsChunker.reset();
    }
    _speechMessageId = mid;
    _pendingAnswerChunks.addAll(_ttsChunker.push(delta));
    if (terminal) _pendingAnswerChunks.addAll(_ttsChunker.flush());
    if (!(_ownPacing?.fillerPlaying ?? false)) _releasePendingAnswer();
    if (terminal) _speechMessageId = null;
  }

  void _cancelStreamingSpeech() {
    _streamSpeechCancelled = true;
    _ttsChunker.reset();
    _pendingAnswerChunks.clear();
    _speechMessageId = null;
    _ownPacing?.cancelTurn(releaseAnswer: false);
    _speechQueue?.stopAll();
    _stopSpeech?.call();
  }

  Future<void> _loadPacingSpeechSettings() async {
    try {
      final settings = await widget.client.settingsGet('speech');
      if (!mounted) return;
      _pacingSpeechSettings = settings;
    } on Object {
      // An unreadable section leaves pacing gated off until the next reload.
    }
  }

  Future<void> _loadPacingCardDocument(String? id) async {
    if (id == null || id.isEmpty) {
      _pacingCardDocument = null;
      return;
    }
    try {
      final card = await widget.client.cardsGet(id);
      if (!mounted || _selectedCardId != id) return;
      _pacingCardDocument = card;
    } on Object {
      if (mounted && _selectedCardId == id) _pacingCardDocument = null;
    }
  }

  /// Stop the in-flight turn via the daemon's `chat.cancel` verb and halt any
  /// active speech playback immediately.
  Future<void> _stop() async {
    _cancelStreamingSpeech();
    final cancelled = await _composer.stopGeneration();
    if (!mounted || !cancelled) return;
    final pinned = _isAtBottom;
    _followBottomIfPinned(pinned);
    setState(() {
      _assistantStreaming = false;
      _activeMessageId = null;
      _deltaBuffer.clear();
      _streamError = null;
    });
  }

  /// The composer's two-state button: Stop while a turn is open, Send
  /// otherwise (`WhisperComposerBar.onSubmit`).
  void _onSubmit() {
    // Any send (button, keyboard or a failed retry) clears a pending
    // double-Enter window so a later single Enter cannot commit a turn.
    _lastComposerEnterMs = 0;
    _lastSuggestEnterMs = 0;
    // A real send clears the producer panel and invalidates any in-flight
    // suggestion request; a Stop press just cancels the turn (suggestions
    // were already cleared when that turn's send started).
    if (!_composer.canStop) {
      if (_producerPanelVisible || _streamError != null) {
        setState(() {
          if (_producerPanelVisible) {
            _clearProducerPanel();
          } else {
            _producerGeneration++;
          }
          _streamError = null;
        });
      } else {
        _producerGeneration++;
      }
    }
    if (_composer.canStop) {
      unawaited(_stop());
      return;
    }
    // Dictation never outlives a send: stop capture first so no session
    // leaks past the turn it dictated (the TS composer stops listening
    // before ingest for the same reason).
    if (_micListening) unawaited(_stopMicDictation());
    unawaited(_composer.handleSend());
  }

  /// Pick an image and queue it for the next send. A read failure surfaces
  /// through the composer's existing error path; the draft stays intact.
  Future<void> _onPickImage() async {
    final List<PlatformFile> picked;
    try {
      picked = await FilePicker.pickFiles(
        type: FileType.custom,
        allowedExtensions: const <String>['png', 'jpg', 'jpeg', 'webp', 'gif'],
      );
    } on Object catch (e) {
      if (mounted) {
        setState(() => _contextError = 'Could not read the attached file: $e');
      }
      return;
    }
    if (!mounted) return;
    for (final file in picked) {
      try {
        final bytes = await file.readAsBytes();
        final url = file.path ?? file.uri.toString();
        _composer.addAttachment(
          'image',
          url,
          bytes: bytes,
          fileName: file.name,
        );
      } on Object catch (e) {
        if (mounted) {
          setState(
            () => _contextError = 'Could not read the attached file: $e',
          );
        }
        return;
      }
    }
  }

  /// Composer key routing, mirroring `basic-text-area.vue:onKeyDown`.
  ///
  /// The enclosing [Focus] sees keys before `DefaultTextEditingShortcuts`, so
  /// [KeyEventResult.handled] suppresses the text field's default newline /
  /// cursor action while `ignored` lets it insert a newline.
  bool _handleComposerKey(KeyEvent event) {
    final key = event.logicalKey;
    if (key == LogicalKeyboardKey.arrowUp) return _composer.recallPrevious();
    if (key == LogicalKeyboardKey.arrowDown) return _composer.recallNext();
    if (key != LogicalKeyboardKey.enter &&
        key != LogicalKeyboardKey.numpadEnter) {
      return false;
    }
    // A held Enter must not re-enter onSubmit: the first send makes the
    // button a Stop button, so a repeat would cancel the turn just started.
    if (event is KeyRepeatEvent) return false;

    // Any valid composing range means the IME owns Enter (the confirm
    // keystroke), matching `KeyboardEvent.isComposing` in the TS composer.
    final composing = _composer.input.value.composing;
    if (composing.isValid) return false;
    // This Flutter SDK's KeyEvent has no modifier getters, so the modifier
    // state comes from the keyboard (the TS reference reads it per event).
    // Shift+Enter is always a newline, in every send mode.
    final keyboard = HardwareKeyboard.instance;
    if (keyboard.isShiftPressed) return false;

    final hasPrimaryModifier =
        keyboard.isControlPressed || keyboard.isMetaPressed;
    final isPlainEnter = !hasPrimaryModifier;
    final isCtrlEnter = hasPrimaryModifier;
    final mode = _composer.sendMode;
    final suggestMode = _composer.suggestMode;
    final now = widget.now().millisecondsSinceEpoch;

    // --- Producer suggest (checked before send, like the Vue composer) ---
    // A loading panel consumes the trigger without re-issuing a request;
    // an empty/whitespace draft is a consumed no-op from the keyboard.
    bool triggerSuggest() {
      // A successful trigger must not leave a stale double-Enter window
      // that a later plain Enter could interpret as a send.
      _lastComposerEnterMs = 0;
      if (_producerLoading || _composer.isComposing) return true;
      if (_composer.input.text.trim().isEmpty) return true;
      unawaited(_generateProducerSuggestions());
      return true;
    }

    if (suggestMode != 'disabled') {
      if (suggestMode == 'enter' && isPlainEnter) {
        return triggerSuggest();
      }
      if (suggestMode == 'ctrl-enter' && isCtrlEnter) {
        return triggerSuggest();
      }
      if (suggestMode == 'double-enter' && isPlainEnter) {
        if (now - _lastSuggestEnterMs <= 350 && _lastSuggestEnterMs != 0) {
          _lastSuggestEnterMs = 0;
          return triggerSuggest();
        }
        _lastSuggestEnterMs = now;
      }
    }

    if (mode == ChatComposerController.defaultSendMode && isPlainEnter) {
      _onSubmit();
      return true;
    }
    if (mode == 'ctrl-enter' && hasPrimaryModifier) {
      _onSubmit();
      return true;
    }
    if (mode == 'double-enter' && isPlainEnter) {
      if (now - _lastComposerEnterMs <= 350 && _lastComposerEnterMs != 0) {
        _lastComposerEnterMs = 0;
        _onSubmit();
        return true;
      }
      _lastComposerEnterMs = now;
    }
    return false;
  }

  /// Replay prior turns when a session is opened. Missing history (empty
  /// session) and an unregistered/failing `chat.history` are both non-fatal:
  /// the user can still chat, the screen just starts empty.
  Future<void> _loadHistory() async {
    final sid = _composer.sessionId;
    if (sid == null || sid.isEmpty) return;
    // Only bump once there is a read to guard: a sessionless reload must not
    // invalidate an in-flight GenUI parse for the still-empty transcript.
    final generation = ++_historyReadGeneration;
    final startedStreaming = _assistantStreaming;
    final startedMid = _activeMessageId;
    final startedComposing = _composer.isComposing;
    final startedCount = _messages.length;
    bool stillCurrent() => _transcriptUnchanged(
      generation: generation,
      sid: sid,
      streaming: startedStreaming,
      mid: startedMid,
      composing: startedComposing,
      messageCount: startedCount,
    );
    try {
      final page = await widget.client.chatHistoryPage(sid);
      final messages = await Future.wait(page.items.map(_messageFromHistory));
      if (!stillCurrent()) return;
      setState(() {
        _messages
          ..clear()
          ..addAll(messages.toList());
        _historyCursor = page.nextCursor;
        _historyUnavailable = false;
      });
    } on DaemonClientException {
      if (!stillCurrent()) return;
      setState(() => _historyUnavailable = true);
    }
  }

  /// True only while the generation/session that started a read still owns
  /// the transcript. Reloads and session switches bump the generation; a
  /// switch also changes the session id even when no history read is needed.
  bool _readStillCurrent(int generation, String? sid) =>
      mounted &&
      generation == _historyReadGeneration &&
      _composer.sessionId == sid;

  /// Also refuse a late read result when a send or stream mutated the
  /// transcript while its RPC and GenUI parses were in flight.
  bool _transcriptUnchanged({
    required int generation,
    required String? sid,
    required bool streaming,
    required String? mid,
    required bool composing,
    required int messageCount,
  }) =>
      _readStillCurrent(generation, sid) &&
      _assistantStreaming == streaming &&
      _activeMessageId == mid &&
      _composer.isComposing == composing &&
      _messages.length == messageCount;

  /// Append the next (older) history page ahead of the loaded transcript.
  Future<void> _loadOlderHistory() async {
    final sid = _composer.sessionId;
    final cursor = _historyCursor;
    if (sid == null || sid.isEmpty || cursor == null || _historyLoading) {
      return;
    }
    final generation = _historyReadGeneration;
    setState(() => _olderPageGeneration = generation);
    try {
      final page = await widget.client.chatHistoryPage(sid, cursor: cursor);
      // Older turns go above the current transcript; newest pages are loaded
      // first, so they are prepended in their existing oldest-first order.
      final messages = await Future.wait(page.items.map(_messageFromHistory));
      if (!_readStillCurrent(generation, sid)) return;
      final existing = _messages.toList();
      final older = messages.toList();
      // Prepending grows the content above the viewport. Capture the current
      // geometry before the rebuild, then shift the offset by that growth so
      // the same rows stay under the user's eyes (history.vue loadMore).
      final controller = _scrollController;
      final hadClient = controller.hasClients;
      final oldExtent = hadClient ? controller.position.maxScrollExtent : 0.0;
      final oldOffset = hadClient ? controller.offset : 0.0;
      setState(() {
        _historyCursor = page.nextCursor;
        _messages
          ..clear()
          ..addAll(older)
          ..addAll(existing);
      });
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (!_readStillCurrent(generation, sid) || !controller.hasClients) {
          return;
        }
        final delta = controller.position.maxScrollExtent - oldExtent;
        if (delta > 0) controller.jumpTo(oldOffset + delta);
      });
    } on DaemonClientException catch (e) {
      if (_readStillCurrent(generation, sid)) {
        setState(() => _contextError = e.message);
      }
    } finally {
      if (mounted && _olderPageGeneration == generation) {
        setState(() => _olderPageGeneration = null);
      }
    }
  }

  /// Drain every `cards.list` page (200 at a time) so the character
  /// dropdown reaches beyond page 1. The keyset cursor strictly advances
  /// and the non-empty guard stops legacy empty pages from spinning.
  Future<List<Map<String, dynamic>>> _loadAllCards(int generation) async {
    final cards = <Map<String, dynamic>>[];
    var page = await widget.client.cardsListPage(limit: 200);
    while (true) {
      if (!mounted || generation != _contextReadGeneration) {
        return cards;
      }
      cards.addAll(page.items);
      if (!page.truncated || page.nextCursor == null || page.items.isEmpty) {
        break;
      }
      page = await widget.client.cardsListPage(
        limit: 200,
        cursor: page.nextCursor,
      );
    }
    return cards;
  }

  Future<void> _loadContext() async {
    final generation = ++_contextReadGeneration;
    try {
      final results = await Future.wait<List<Map<String, dynamic>>>(
        <Future<List<Map<String, dynamic>>>>[
          widget.client.sessionsList(),
          _loadAllCards(generation),
        ],
      );
      if (!mounted || generation != _contextReadGeneration) return;
      setState(() {
        _sessions = results[0];
        _cards = results[1];
        _selectedCardId ??= _cards.isEmpty
            ? null
            : (_cards.first['id'] as String?);
        _contextError = null;
        _cardMetadata = null;
        _metadataError = null;
        _metadataReadBusy = false;
      });
      unawaited(_loadCardMetadata(_selectedCardId));
      unawaited(_loadCardArchetypeKey(_selectedCardId));
      if (_pacingCardDocument == null) {
        unawaited(_loadPacingCardDocument(_selectedCardId));
      }
      if (_pacingSpeechSettings == null) {
        unawaited(_loadPacingSpeechSettings());
      }
    } on Object catch (e) {
      if (!mounted || generation != _contextReadGeneration) return;
      setState(
        () => _contextError = e is DaemonClientException
            ? e.message
            : 'Could not load chat context: $e',
      );
    }
  }

  /// Read the active card's explicit persona key via `cards.get`. The key is
  /// cleared before every read, so a card switch or a failed read can never
  /// leave a previous card's decoration on a new bubble (fail-closed).
  Future<void> _loadCardArchetypeKey(String? id) async {
    final generation = ++_archetypeReadGeneration;
    if (mounted && generation == _archetypeReadGeneration) {
      setState(() => _cardArchetypeKey = null);
    }
    if (id == null || id.isEmpty) return;
    String? key;
    try {
      key = archetypeKeyFromCard(await widget.client.cardsGet(id));
    } on Object {
      key = null;
    }
    if (!mounted || generation != _archetypeReadGeneration) return;
    setState(() => _cardArchetypeKey = key);
  }

  Future<void> _loadCardMetadata(String? id) {
    if (id == null || id.isEmpty) {
      // A cleared selection must supersede any in-flight read as well as the
      // cleared view state, even before a replacement read is issued.
      _metadataOperation.invalidate();
      if (mounted) {
        setState(() {
          _cardMetadata = null;
          _metadataError = null;
          _metadataReadBusy = false;
        });
      }
      return Future<void>.value();
    }
    return _metadataOperation.request(
      () => widget.client.cardsMetadata(id),
      onStart: (gen) => _metadataOperation.guard(gen, () {
        if (mounted) {
          setState(() {
            _metadataReadBusy = true;
            _metadataError = null;
          });
        }
      }),
      onResult: (data, gen) => _metadataOperation.guard(gen, () {
        if (!mounted) return;
        setState(() {
          _cardMetadata = data;
          _metadataReadBusy = false;
        });
      }),
      onError: (error, _, gen) => _metadataOperation.guard(gen, () {
        if (!mounted) return;
        setState(() {
          _metadataError = error is DaemonClientException
              ? error.message
              : 'Could not load card metadata: $error';
          _metadataReadBusy = false;
        });
      }),
    );
  }

  Future<void> _setCardMetadata({
    required bool liked,
    required bool bookmarked,
  }) async {
    final id = _selectedCardId;
    if (id == null || id.isEmpty) {
      return;
    }
    final generation = ++_metadataWriteGeneration;
    if (mounted) {
      setState(() {
        _metadataWriteBusy = true;
        _metadataError = null;
      });
    }

    // A superseded write must not clear the busy flag or publish: the newest
    // write owns both until its own terminal. A card switch also invalidates
    // the write's view state even when no newer write was issued.
    void settle(int gen, String cardId, void Function() publish) {
      if (!mounted || gen != _metadataWriteGeneration) return;
      setState(() {
        if (cardId == _selectedCardId) publish();
        _metadataWriteBusy = false;
      });
    }

    try {
      final data = await widget.client.cardsMetadataSet(
        id,
        liked: liked,
        bookmarked: bookmarked,
      );
      settle(generation, id, () => _cardMetadata = data);
    } on DaemonClientException catch (e) {
      settle(generation, id, () => _metadataError = e.message);
    } on Object catch (e) {
      settle(
        generation,
        id,
        () => _metadataError = 'Could not update card metadata: $e',
      );
    }
  }

  void _resetTranscript() {
    ++_historyReadGeneration;
    _historyCursor = null;
    _lastComposerEnterMs = 0;
    _lastSuggestEnterMs = 0;
    _clearProducerPanel();
    _messages.clear();
    _deltaBuffer.clear();
    _activeMessageId = null;
    _assistantStreaming = false;
    _streamError = null;
    _historyUnavailable = false;
    _cue = null;
    _cueSeqByActor.clear();
    _lastTokenSeq.clear();
    _lastTokenIndex.clear();
    _finalizedMessageIds.clear();
    _finalizedMessageOrder.clear();
  }

  void _startNewSession() {
    _resetTranscript();
    _composer.sessionId = null;
    setState(() => _sessionPanelOpen = false);
  }

  Future<void> _openSession(String id) async {
    if (id.isEmpty || id == _composer.sessionId) {
      setState(() => _sessionPanelOpen = false);
      return;
    }
    setState(() {
      _resetTranscript();
      _composer.sessionId = id;
      _sessionPanelOpen = false;
      _sessionActionStatus = null;
      _sessionActionError = null;
    });
    // Mirror the switch to the daemon's single global active session.
    // Per TS setActiveSession this is a hint only: a failure must not
    // block the local open, so it lands in the panel status instead.
    final generation = _historyReadGeneration;
    try {
      await widget.client.sessionsActivate(id);
    } on DaemonClientException catch (e) {
      if (!_readStillCurrent(generation, id)) return;
      setState(() => _sessionActionError = e.message);
    }
    if (_readStillCurrent(generation, id)) await _loadHistory();
  }

  /// Fork the open session through its [messageIndex]-th message
  /// (inclusive), mirroring the TS per-message fork actions, then open
  /// the fork on this screen. A failed fork leaves the transcript alone.
  Future<void> _forkFromMessage(int messageIndex) async {
    final sourceId = _composer.sessionId;
    if (sourceId == null || sourceId.isEmpty || _sessionActionBusy) return;
    setState(() {
      _sessionActionBusy = true;
      _sessionPanelOpen = false;
      _sessionActionStatus = null;
      _sessionActionError = null;
    });
    try {
      final newId = await widget.client.sessionsFork(
        sourceId,
        atIndex: messageIndex + 1,
      );
      if (!mounted) return;
      setState(() {
        _resetTranscript();
        _composer.sessionId = newId;
        _sessionActionStatus = 'Forked session $sourceId into $newId';
      });
      await _loadHistory();
      if (mounted) await _loadContext();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _sessionActionError = e.message);
    } finally {
      if (mounted) setState(() => _sessionActionBusy = false);
    }
  }

  /// Fork the whole open session from the session panel, then open the
  /// fork. Same failure contract as [_forkFromMessage].
  Future<void> _forkOpenSession() async {
    final sourceId = _composer.sessionId;
    if (sourceId == null || sourceId.isEmpty || _sessionActionBusy) return;
    setState(() {
      _sessionActionBusy = true;
      _sessionActionStatus = null;
      _sessionActionError = null;
    });
    try {
      final newId = await widget.client.sessionsFork(sourceId);
      if (!mounted) return;
      setState(() {
        _resetTranscript();
        _composer.sessionId = newId;
        _sessionPanelOpen = false;
        _sessionActionStatus = 'Forked session $sourceId into $newId';
      });
      await _loadHistory();
      if (mounted) await _loadContext();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _sessionActionError = e.message);
    } finally {
      if (mounted) setState(() => _sessionActionBusy = false);
    }
  }

  Future<void> _manageSessions() async {
    setState(() => _sessionPanelOpen = false);
    await Navigator.of(context).push<void>(
      MaterialPageRoute<void>(
        builder: (_) => SessionsScreen(client: widget.client),
      ),
    );
    if (mounted) await _loadContext();
  }

  Future<_ChatMessage> _messageFromHistory(Map<String, dynamic> turn) async {
    final text = (turn['content'] as String?) ?? '';
    final rawCreatedAt = turn['createdAt'];
    // DateTime throws on out-of-range epochs; malformed history must not
    // break the build. Daemon stamps positive ms, so bound to that range.
    const maxEpochMs = 8640000000000000;
    final createdAt =
        rawCreatedAt is int && rawCreatedAt > 0 && rawCreatedAt <= maxEpochMs
        ? rawCreatedAt
        : null;
    if (turn['role'] == 'user') {
      return _ChatMessage.user(text, createdAt: createdAt);
    }
    // Persisted assistant turns are already final: parse their full text so
    // replayed sessions show the same dynamic widgets as a live turn.
    final parsed = await _parseGenUi(text);
    return _ChatMessage.assistant(
      parsed.text,
      surfaceIds: parsed.surfaceIds,
      genUiFailed: parsed.failed,
      createdAt: createdAt,
    );
  }

  int? _lastAssistantIndex() {
    for (var i = _messages.length - 1; i >= 0; i--) {
      if (!_messages[i].isUser) return i;
    }
    return null;
  }

  Future<AiriGenUiTurn> _parseGenUi(String output) async {
    try {
      return await _genUi.parseTurn(output);
    } on Object {
      return AiriGenUiTurn(
        text: output,
        surfaceIds: const <String>[],
        failed: true,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    return AnimatedBuilder(
      animation: _composer,
      builder: (context, _) => _build(context),
    );
  }

  Widget _build(BuildContext context) {
    final sending = _composer.isComposing;
    final error = _composer.error;
    return Material(
      child: Column(
        children: <Widget>[
          Column(
            children: <Widget>[
              ChatProviderNudge(
                provider: _composer.activeProvider,
                model: _composer.activeModel,
                onOpenSettings: widget.onOpenProviderSettings,
              ),
              Padding(
                key: const Key('chat-context-bar'),
                padding: const EdgeInsets.symmetric(
                  horizontal: 12,
                  vertical: 4,
                ),
                child: Row(
                  children: <Widget>[
                    IconButton(
                      key: const Key('chat-sessions-button'),
                      icon: const Icon(Icons.forum_outlined),
                      tooltip: 'Sessions',
                      onPressed: () => setState(
                        () => _sessionPanelOpen = !_sessionPanelOpen,
                      ),
                    ),
                    const SizedBox(width: 8),
                    Expanded(
                      child: Text(
                        _composer.sessionId == null
                            ? 'New chat'
                            : 'Session ${_composer.sessionId}',
                        overflow: TextOverflow.ellipsis,
                      ),
                    ),
                    if (_composer.sessionId != null &&
                        _composer.sessionId!.isNotEmpty)
                      IconButton(
                        key: const Key('chat-fork-session'),
                        icon: const Icon(Icons.call_split),
                        tooltip: 'Fork session',
                        onPressed: _sessionActionBusy
                            ? null
                            : () => unawaited(_forkOpenSession()),
                      ),
                    const SizedBox(width: 8),
                    DropdownButton<String?>(
                      key: const Key('chat-character-dropdown'),
                      value: _selectedCardId,
                      hint: const Text('Character'),
                      items: <DropdownMenuItem<String?>>[
                        const DropdownMenuItem<String?>(
                          value: null,
                          child: Text('No character'),
                        ),
                        for (final card in _cards)
                          DropdownMenuItem<String?>(
                            value: card['id'] as String?,
                            child: Text(
                              (card['name'] as String?) ??
                                  (card['id'] as String?) ??
                                  '',
                            ),
                          ),
                      ],
                      onChanged: (value) {
                        setState(() => _selectedCardId = value);
                        unawaited(_loadCardMetadata(value));
                        unawaited(_loadCardArchetypeKey(value));
                        unawaited(_loadPacingCardDocument(value));
                      },
                    ),
                  ],
                ),
              ),
              if (_selectedCardId != null && _cardMetadata != null)
                Padding(
                  key: const Key('chat-character-metadata'),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 4,
                  ),
                  child: Row(
                    children: <Widget>[
                      IconButton(
                        key: const Key('chat-character-liked'),
                        icon: Icon(
                          _cardMetadata!.liked
                              ? Icons.favorite
                              : Icons.favorite_border,
                        ),
                        tooltip: 'Liked',
                        onPressed: _metadataBusy
                            ? null
                            : () => unawaited(
                                _setCardMetadata(
                                  liked: !_cardMetadata!.liked,
                                  bookmarked: _cardMetadata!.bookmarked,
                                ),
                              ),
                      ),
                      IconButton(
                        key: const Key('chat-character-bookmarked'),
                        icon: Icon(
                          _cardMetadata!.bookmarked
                              ? Icons.bookmark
                              : Icons.bookmark_border,
                        ),
                        tooltip: 'Bookmarked',
                        onPressed: _metadataBusy
                            ? null
                            : () => unawaited(
                                _setCardMetadata(
                                  liked: _cardMetadata!.liked,
                                  bookmarked: !_cardMetadata!.bookmarked,
                                ),
                              ),
                      ),
                      const SizedBox(width: 8),
                      Expanded(
                        child: Text(
                          _cardMetadata!.liked ? 'Liked' : 'Not liked',
                          overflow: TextOverflow.ellipsis,
                        ),
                      ),
                      if (_metadataBusy)
                        const SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        ),
                    ],
                  ),
                ),
              if (_sessionActionStatus != null)
                Padding(
                  key: const Key('chat-session-action-status'),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 4,
                  ),
                  child: Text(_sessionActionStatus!),
                ),
              if (_sessionActionError != null)
                Padding(
                  key: const Key('chat-session-action-error'),
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 4,
                  ),
                  child: Text(
                    _sessionActionError!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
              if (_sessionPanelOpen)
                SizedBox(
                  height: 200,
                  child: ListView(
                    children: <Widget>[
                      ListTile(
                        key: const Key('chat-new-session'),
                        leading: const Icon(Icons.add),
                        title: const Text('New chat'),
                        onTap: _startNewSession,
                      ),
                      for (final s in _sessions)
                        ListTile(
                          title: Text(
                            (s['title'] as String?) ??
                                (s['id'] as String?) ??
                                '',
                          ),
                          subtitle: Text((s['id'] as String?) ?? ''),
                          onTap: () => unawaited(
                            _openSession((s['id'] as String?) ?? ''),
                          ),
                        ),
                      ListTile(
                        key: const Key('chat-manage-sessions'),
                        leading: const Icon(Icons.settings_outlined),
                        title: const Text('Manage sessions'),
                        onTap: _manageSessions,
                      ),
                    ],
                  ),
                ),
              if (_contextError != null)
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 4,
                  ),
                  child: Text(
                    _contextError!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
              if (_metadataError != null)
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 4,
                  ),
                  child: Text(
                    _metadataError!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
            ],
          ),
          Expanded(
            child: ListView.builder(
              controller: _scrollController,
              padding: const EdgeInsets.all(16),
              itemCount: _messages.length + (_historyCursor == null ? 0 : 1),
              itemBuilder: (context, index) {
                if (index == 0 && _historyCursor != null) {
                  return Padding(
                    padding: const EdgeInsets.only(bottom: 8),
                    child: TextButton(
                      key: const Key('chat-load-older-history'),
                      onPressed: _historyLoading ? null : _loadOlderHistory,
                      child: Text(
                        _historyLoading
                            ? 'Loading older…'
                            : 'Load older messages',
                      ),
                    ),
                  );
                }
                final messageIndex = index - (_historyCursor == null ? 0 : 1);
                final m = _messages[messageIndex];
                // Assistant markers are stripped only for display: `m.text`
                // stays raw so GenUI parsing in `_finishGenUiTurn` sees the
                // full turn. Both sides get display-only fence balancing;
                // literally typed user text is never rewritten in storage.
                final displayed = balanceChatCodeFences(
                  m.isUser ? m.text : stripMarkers(m.text),
                );
                final bubble = Card(
                  color: surfaceColorFor(
                    archetypeKey: _cardArchetypeKey,
                    isUser: m.isUser,
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        MarkdownBody(
                          data: displayed.isEmpty ? '…' : displayed,
                          extensionSet: md.ExtensionSet.gitHubFlavored,
                          // Assistant text is untrusted: never fetch remote
                          // images from it (IP leak / tracking / probing).
                          imageBuilder: (_, __, alt) => Text(alt ?? ''),
                        ),
                        // Only history turns carry a createdAt; streamed and
                        // just-sent bubbles stay timestamp-free.
                        if (m.createdAt != null)
                          Align(
                            alignment: Alignment.centerRight,
                            child: Text(
                              // The app declares only Locale('en'); intl has
                              // no bare 'en' date data, so use the format the
                              // Vue reference uses for en-US.
                              DateFormat.jm('en_US').format(
                                DateTime.fromMillisecondsSinceEpoch(
                                  m.createdAt!,
                                ),
                              ),
                              key: Key('chat-timestamp-$messageIndex'),
                              style: Theme.of(context).textTheme.bodySmall,
                            ),
                          ),
                        Align(
                          alignment: Alignment.centerRight,
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            children: <Widget>[
                              if (_composer.sessionId != null &&
                                  _composer.sessionId!.isNotEmpty)
                                IconButton(
                                  key: Key('chat-fork-$messageIndex'),
                                  icon: const Icon(Icons.call_split, size: 18),
                                  tooltip: 'Fork from here',
                                  onPressed: _sessionActionBusy
                                      ? null
                                      : () => unawaited(
                                          _forkFromMessage(messageIndex),
                                        ),
                                ),
                              IconButton(
                                key: Key('chat-copy-$messageIndex'),
                                icon: const Icon(
                                  Icons.copy_all_outlined,
                                  size: 18,
                                ),
                                tooltip: 'Copy source',
                                // Copy the source, not the fence-balanced
                                // display: synthetic closers are not authored
                                // by the model (or the user).
                                onPressed: () => Clipboard.setData(
                                  ClipboardData(
                                    text: m.isUser
                                        ? m.text
                                        : stripMarkers(m.text),
                                  ),
                                ),
                              ),
                            ],
                          ),
                        ),
                        for (final surfaceId in m.surfaceIds)
                          Padding(
                            padding: const EdgeInsets.only(top: 8),
                            child: _genUi.surfaceWidget(surfaceId),
                          ),
                        if (m.genUiFailed && m.surfaceIds.isEmpty)
                          const Padding(
                            padding: EdgeInsets.only(top: 8),
                            child: Text(
                              'A dynamic widget could not be displayed.',
                            ),
                          ),
                      ],
                    ),
                  ),
                );
                return Align(
                  alignment: m.isUser
                      ? Alignment.centerRight
                      : Alignment.centerLeft,
                  // Only assistant content is styled; the user Card is used
                  // verbatim and never inspected for a persona key.
                  child: m.isUser
                      ? bubble
                      : ArchetypeStyledBubble(
                          archetypeKey: _cardArchetypeKey,
                          isUser: false,
                          child: bubble,
                        ),
                );
              },
            ),
          ),
          if (error != null)
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12),
              child: Text(
                error,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_streamError != null)
            Padding(
              key: const Key('chat-stream-error'),
              padding: const EdgeInsets.symmetric(horizontal: 12),
              child: Text(
                _streamError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_cue != null)
            Padding(
              key: const Key('emotion-cue'),
              padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 4),
              child: Row(
                children: <Widget>[
                  const Icon(Icons.emoji_emotions_outlined, size: 18),
                  const SizedBox(width: 8),
                  Expanded(
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        Text(_cue!.label),
                        Text(
                          'Intensity ${(_cue!.intensity * 100).round()}% · '
                          'seq ${_cue!.seq ?? '?'} · ts ${_cue!.tsMs ?? '?'}',
                          style: Theme.of(context).textTheme.bodySmall,
                        ),
                      ],
                    ),
                  ),
                  SizedBox(
                    width: 56,
                    child: LinearProgressIndicator(value: _cue!.intensity),
                  ),
                ],
              ),
            ),
          if (_historyUnavailable)
            const Padding(
              padding: EdgeInsets.symmetric(horizontal: 12),
              child: Text('Chat history unavailable for this session.'),
            ),
          if (_composer.attachments.isNotEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(horizontal: 12),
              child: Wrap(
                spacing: 8,
                children: <Widget>[
                  for (var i = 0; i < _composer.attachments.length; i++)
                    Chip(
                      key: Key('chat-attachment-$i'),
                      label: Text(
                        _composer.attachments[i].fileName ??
                            _composer.attachments[i].url,
                      ),
                      onDeleted: () => _composer.removeAttachmentAt(i),
                    ),
                ],
              ),
            ),
          if (_micError != null)
            Padding(
              key: const Key('chat-mic-error'),
              padding: const EdgeInsets.symmetric(horizontal: 12),
              child: Text(
                _micError!,
                style: TextStyle(color: Theme.of(context).colorScheme.error),
              ),
            ),
          if (_micListening)
            const Padding(
              key: Key('chat-mic-listening'),
              padding: EdgeInsets.symmetric(horizontal: 12),
              child: Text('Listening… tap the mic again to stop.'),
            ),
          if (_producerPanelVisible)
            Padding(
              key: const Key('chat-producer-panel'),
              padding: const EdgeInsets.fromLTRB(12, 8, 12, 0),
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                mainAxisSize: MainAxisSize.min,
                children: <Widget>[
                  if (_producerLoading)
                    const Row(
                      key: Key('chat-producer-loading'),
                      children: <Widget>[
                        SizedBox(
                          width: 16,
                          height: 16,
                          child: CircularProgressIndicator(strokeWidth: 2),
                        ),
                        SizedBox(width: 8),
                        Expanded(child: Text('Generating suggestions…')),
                      ],
                    ),
                  if (_producerError != null)
                    Row(
                      key: const Key('chat-producer-error-row'),
                      children: <Widget>[
                        Expanded(
                          child: Text(
                            _producerError!,
                            key: const Key('chat-producer-error'),
                            style: TextStyle(
                              color: Theme.of(context).colorScheme.error,
                            ),
                          ),
                        ),
                        TextButton(
                          key: const Key('chat-producer-retry'),
                          onPressed: _producerLoading
                              ? null
                              : () => unawaited(
                                  _generateProducerSuggestions(
                                    guidance: _producerLastGuidance,
                                  ),
                                ),
                          child: const Text('Retry'),
                        ),
                      ],
                    ),
                  for (var i = 0; i < _producerChoices.length; i++)
                    Padding(
                      padding: const EdgeInsets.only(bottom: 8),
                      child: InkWell(
                        key: Key('chat-producer-choice-$i'),
                        onTap: _producerLoading
                            ? null
                            : () => _applyProducerChoice(_producerChoices[i]),
                        child: Card(
                          margin: EdgeInsets.zero,
                          child: Padding(
                            padding: const EdgeInsets.all(12),
                            child: Column(
                              crossAxisAlignment: CrossAxisAlignment.start,
                              mainAxisSize: MainAxisSize.min,
                              children: <Widget>[
                                Text(
                                  _producerChoices[i].title,
                                  key: Key('chat-producer-choice-title-$i'),
                                  style: Theme.of(context).textTheme.titleSmall,
                                ),
                                const SizedBox(height: 4),
                                Text(
                                  _producerChoices[i].message,
                                  key: Key('chat-producer-choice-message-$i'),
                                ),
                              ],
                            ),
                          ),
                        ),
                      ),
                    ),
                  Align(
                    alignment: Alignment.centerRight,
                    child: TextButton(
                      key: const Key('chat-producer-dismiss'),
                      onPressed: _dismissProducer,
                      child: const Text('Dismiss'),
                    ),
                  ),
                ],
              ),
            ),
          SafeArea(
            child: Padding(
              padding: const EdgeInsets.all(12),
              child: Row(
                children: <Widget>[
                  Expanded(
                    // Local Focus so recall keys are consumed only while the
                    // composer has focus and a later generic Shortcuts/Focus
                    // wrapper can still compose around it.
                    child: Focus(
                      onKeyEvent: (node, event) {
                        if (event is! KeyDownEvent &&
                            event is! KeyRepeatEvent) {
                          return KeyEventResult.ignored;
                        }
                        return _handleComposerKey(event)
                            ? KeyEventResult.handled
                            : KeyEventResult.ignored;
                      },
                      child: TextField(
                        controller: _composer.input,
                        enabled: !sending,
                        maxLines: null,
                        decoration: const InputDecoration(hintText: 'Message'),
                      ),
                    ),
                  ),
                  const SizedBox(width: 8),
                  IconButton(
                    key: const Key('chat-mic-button'),
                    onPressed: (sending || _micBusy)
                        ? null
                        : () => unawaited(_toggleMic()),
                    icon: Icon(
                      _micListening ? Icons.mic : Icons.mic_none_outlined,
                      color: _micListening
                          ? Theme.of(context).colorScheme.error
                          : null,
                    ),
                    tooltip: _micListening ? 'Stop dictation' : 'Voice input',
                  ),
                  const SizedBox(width: 4),
                  IconButton(
                    key: const Key('chat-attach-image'),
                    onPressed: sending ? null : () => unawaited(_onPickImage()),
                    icon: const Icon(Icons.attach_file),
                    tooltip: 'Attach image',
                  ),
                  const SizedBox(width: 4),
                  IconButton(
                    key: const Key('chat-producer-button'),
                    // Enabled while a panel is up (tap dismisses, including
                    // during loading) and otherwise only when not sending.
                    onPressed: (_producerPanelVisible || !sending)
                        ? _onProducerButton
                        : null,
                    icon: const Icon(Icons.auto_awesome),
                    tooltip: _producerPanelVisible
                        ? 'Dismiss suggestions'
                        : 'Suggest replies',
                  ),
                  const SizedBox(width: 4),
                  IconButton(
                    onPressed: _onSubmit,
                    icon: sending
                        ? const Icon(Icons.stop)
                        : const Icon(Icons.send),
                    tooltip: sending ? 'Stop' : 'Send',
                  ),
                ],
              ),
            ),
          ),
        ],
      ),
    );
  }
}

class _EmotionCue {
  const _EmotionCue({
    required this.tag,
    required this.kind,
    required this.intensity,
    required this.actorId,
    this.seq,
    this.tsMs,
  });

  final String tag;
  final String kind;
  final double intensity;
  final String actorId;
  final int? seq;
  final int? tsMs;

  String get label {
    final className = switch (kind) {
      'motion' => 'Motion',
      'vfx' => 'VFX',
      _ => 'Emotion',
    };
    final actor = actorId.isEmpty ? '' : ' · $actorId';
    return '$className cue: $tag$actor';
  }
}

class _ChatMessage {
  const _ChatMessage({
    required this.isUser,
    required this.text,
    this.surfaceIds = const <String>[],
    this.genUiFailed = false,
    this.createdAt,
  });

  factory _ChatMessage.user(String t, {int? createdAt}) =>
      _ChatMessage(isUser: true, text: t, createdAt: createdAt);
  factory _ChatMessage.assistant(
    String t, {
    List<String> surfaceIds = const <String>[],
    bool genUiFailed = false,
    int? createdAt,
  }) => _ChatMessage(
    isUser: false,
    text: t,
    surfaceIds: surfaceIds,
    genUiFailed: genUiFailed,
    createdAt: createdAt,
  );

  final bool isUser;
  final String text;
  final List<String> surfaceIds;
  final bool genUiFailed;
  final int? createdAt;

  _ChatMessage copyWith({
    String? text,
    List<String>? surfaceIds,
    bool? genUiFailed,
  }) => _ChatMessage(
    isUser: isUser,
    text: text ?? this.text,
    surfaceIds: surfaceIds ?? this.surfaceIds,
    genUiFailed: genUiFailed ?? this.genUiFailed,
    createdAt: createdAt,
  );
}
