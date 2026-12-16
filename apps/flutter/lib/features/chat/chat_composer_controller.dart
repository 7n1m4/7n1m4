// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:flutter/widgets.dart';

import '../../daemon_client/daemon_client.dart';
import 'chat_terminal_frame.dart';
import 'composer_draft_store.dart';

/// Map-valued JSON object, or null when the field has another shape.
Map<String, dynamic>? _asMap(Object? value) =>
    value is Map<String, dynamic> ? value : null;

/// List-valued JSON, or an empty list when the field has another shape.
List<Object?> _asList(Object? value) =>
    value is List ? value : const <Object?>[];

/// Build the camelCase `PersonaPrompt` sections from one daemon card document.
///
/// Mirrors `buildPersonaPrompt` in `airi-card.ts` (wire type `PersonaPrompt` in
/// `anima-channel`): only card-owned sections cross; the daemon keeps
/// system/A2UI/grounding text. Accepts both the ccv3 `data` envelope and a bare
/// card, and both camelCase and snake_case field names.
Map<String, dynamic>? personaFromCardDocument(Map<String, dynamic>? card) {
  if (card == null) return null;
  final doc = _asMap(card['data']) ?? card;
  final airi = _asMap(_asMap(doc['extensions'])?['airi']);

  // Zero-prompt recurrent state cartridges bake persona into h0 weights.
  if (_asMap(airi?['rwkv'])?['zeroPromptVerified'] == true) return null;

  final persona = <String, dynamic>{};

  void put(String key, Object? value) {
    if (value is String && value.isNotEmpty) persona[key] = value;
  }

  put('systemPrompt', doc['systemPrompt'] ?? doc['system_prompt']);
  put('nickname', doc['nickname']);
  put('description', doc['description']);
  put('personality', doc['personality']);
  put('scenario', doc['scenario']);

  // ccv3 has no `greetings`: its first message is greeting zero, followed by
  // alternate greetings (see normalizeCard in airi-card.ts).
  final greetings =
      doc['greetings'] ??
      <Object?>[doc['first_mes'], ..._asList(doc['alternate_greetings'])];
  final greetingValues = _asList(greetings)
      .whereType<String>()
      .where((g) => g.isNotEmpty)
      .toList();
  if (greetingValues.isNotEmpty) persona['greetings'] = greetingValues;

  final acting = _asMap(airi?['acting']);
  final directives = <String>[
    if (acting?['modelExpressionPrompt'] is String)
      acting!['modelExpressionPrompt'] as String,
    if (acting?['speechExpressionPrompt'] is String)
      acting!['speechExpressionPrompt'] as String,
    if (acting?['speechMannerismPrompt'] is String)
      acting!['speechMannerismPrompt'] as String,
    if (acting?['stickerDirectivesPrompt'] is String)
      acting!['stickerDirectivesPrompt'] as String,
  ].where((d) => d.trim().isNotEmpty).toList();
  if (directives.isNotEmpty) persona['actingDirectives'] = directives;

  // Mirror the card-side allowlist gates. Flutter has no artistry-provider
  // config, so artistry is included only when no allowlist restricts it; the
  // other two follow their declared tools exactly.
  final allowedTools = _asMap(
    _asMap(airi?['generation'])?['known'],
  )?['allowedTools'];
  final hasAllowlist = allowedTools is List;
  final tools = _asList(allowedTools);
  bool allows(String tool) => !hasAllowlist || tools.contains(tool);

  if (allows('image_journal')) {
    put('artistryInstruction', _asMap(airi?['artistry'])?['widgetInstruction']);
  }
  if (allows('text_journal')) {
    put(
      'textJournalInstruction',
      _asMap(airi?['textJournal'])?['widgetInstruction'],
    );
  }
  if (tools.isNotEmpty && tools.contains('bash')) {
    put('sandboxInstruction', _asMap(airi?['sandbox'])?['widgetInstruction']);
  }

  return persona.isEmpty ? null : persona;
}

/// A composer attachment.
///
/// Local attachments queued for a send. Images carry their picked bytes
/// (bounded by the daemon's `chat.send` limits, see [ChatComposerController])
/// and cross on send as an `AttachmentDescriptor`; audio and other non-image
/// types stay refused because the daemon allowlist is image-only.
class ChatComposerAttachment {
  const ChatComposerAttachment({
    required this.type,
    required this.url,
    this.bytes,
    this.mimeType,
    this.fileName,
  });

  /// `'image'` or `'audio'`.
  final String type;
  final String url;
  final Uint8List? bytes;
  final String? mimeType;
  final String? fileName;
}

/// Draft, send/stop state and error restore for the chat composer.
///
/// Image attachments cross on `chat.send` as bounded
/// `AttachmentDescriptor`s (daemon allowlist png/jpeg/webp/gif; limits
/// mirrored below). Audio and other non-image attachments stay refused
/// locally — the daemon would reject them — and the draft stays intact.
///
/// Mirrors the deleted `useChatComposer` (packages/stage-ui/src/composables/use-chat-composer.ts, web-death C3 `f40c2d277`)
/// and `WhisperComposerBar.onSubmit`: the draft is cleared only once a send is
/// committed, a failed send puts the text back, and Stop cancels the in-flight
/// turn through `chat.cancel`. The unsent text is mirrored client-locally in
/// [ComposerDraftStore], keyed by session; it never goes to the daemon. The
/// transcript, the token-delta reconciliation and GenUI rehydration stay in
/// the view.
class ChatComposerController extends ChangeNotifier {
  ChatComposerController({
    required this._client,
    this._sessionId,
    this.onMessageCommitted,
    ComposerDraftStore? draftStore,
  }) : _input = TextEditingController(),
       _drafts = draftStore ?? ComposerDraftStore() {
    _input.addListener(_onDraftChanged);
    // Best-effort: an unavailable platform channel leaves an empty draft.
    unawaited(restoreDraft());
  }

  final DaemonClient _client;
  final TextEditingController _input;

  /// Client-local, file-backed drafts (one per session). Never sent to the
  /// daemon; injected in tests so no platform channel is needed.
  final ComposerDraftStore _drafts;

  /// Suppresses the text listener while the controller itself writes the field
  /// (restore, session switch) so those writes do not become new drafts.
  bool _restoring = false;

  /// The empty key holds a draft typed before any session was assigned.
  String get _draftKey => _sessionId ?? '';

  void _onDraftChanged() {
    if (_disposed || _restoring) return;
    _drafts.write(_draftKey, _input.text);
  }

  /// Load the current session's draft into the composer. Safe to call more
  /// than once: it never overwrites text the user has already typed.
  Future<void> restoreDraft() async {
    await _drafts.ready();
    final sessionAtStart = _sessionId;
    final draft = _drafts.read(sessionAtStart ?? '');
    if (_disposed || _sending || _input.text.isNotEmpty) return;
    if (draft == null || draft.isEmpty || _sessionId != sessionAtStart) return;
    _restoring = true;
    _input.text = draft;
    _input.selection = TextSelection.collapsed(offset: draft.length);
    _restoring = false;
    _notify();
  }

  /// Sent-text recall history. View-local only: never persisted, never sent to
  /// the daemon. ArrowUp/ArrowDown rewrite the draft from this list.
  static const int _maxSentTexts = 50;
  final List<String> _sentTexts = <String>[];

  /// Position counting back from the newest entry: -1 means no active recall.
  int _recallIndex = -1;

  /// The text field's controller: the view owns the widget, this owns the value.
  TextEditingController get input => _input;

  /// Context settings loaded from daemon `settings.get('chat')`.
  Map<String, dynamic> _contextSettings = <String, dynamic>{};
  int _settingsGeneration = 0;

  /// Context settings with `settings.get` semantics.
  Map<String, dynamic> get contextSettings => _contextSettings;

  /// Valid values for the daemon-owned `settings/chat/send-mode` verb.
  static const String defaultSendMode = 'enter';
  static const Set<String> validSendModes = <String>{
    'enter',
    'ctrl-enter',
    'double-enter',
  };

  /// Send trigger selected on the daemon (`settings.get('chat')`).
  ///
  /// Read-only mirror: the client never writes this setting back. Missing or
  /// unknown values fall back to 'enter' so an older daemon cannot lock the
  /// composer. Mirrors `useSettingsChat.sendMode`.
  String get sendMode {
    final value = _contextSettings['sendMode'];
    return value is String && validSendModes.contains(value)
        ? value
        : defaultSendMode;
  }

  /// Valid values for the daemon-owned `settings/chat/suggest-mode` verb.
  static const String defaultSuggestMode = 'double-enter';
  static const Set<String> validSuggestModes = <String>{
    'enter',
    'ctrl-enter',
    'double-enter',
    'disabled',
  };

  /// Suggest trigger selected on the daemon (`settings.get('chat')`).
  ///
  /// Read-only mirror mirroring [sendMode]: missing or unknown values fall
  /// back to 'double-enter' (the daemon serde default in `chat_values.dart`)
  /// so the composer cannot be locked out of the safe path.
  String get suggestMode {
    final value = _contextSettings['suggestMode'];
    return value is String && validSuggestModes.contains(value)
        ? value
        : defaultSuggestMode;
  }

  // Mirrors the daemon `chat.send` attachment bounds in
  // `crates/anima-daemon/src/gateway.rs` (`CHAT_ATTACHMENT_*`): oversized
  // picks are refused locally with the same user-facing error surface,
  // never truncated to fit.
  static const int maxAttachmentCount = 4;
  static const int maxAttachmentBytes = 128 * 1024;
  static const int maxAttachmentTotalBytes = 3 * maxAttachmentBytes;
  static const int maxAttachmentFileNameBytes = 256;
  static const int maxAttachmentUrlBytes = 2048;
  static const Set<String> allowedAttachmentMimeTypes = <String>{
    'image/png',
    'image/jpeg',
    'image/webp',
    'image/gif',
  };

  static String? _mimeTypeForFileName(String fileName) {
    final lower = fileName.toLowerCase();
    if (lower.endsWith('.png')) return 'image/png';
    if (lower.endsWith('.jpg') || lower.endsWith('.jpeg')) {
      return 'image/jpeg';
    }
    if (lower.endsWith('.webp')) return 'image/webp';
    if (lower.endsWith('.gif')) return 'image/gif';
    return null;
  }

  /// Attachments queued for the next send. Empty until the picker lands.
  final List<ChatComposerAttachment> attachments = <ChatComposerAttachment>[];

  String? _sessionId;

  /// Monotonic session-switch count. An id comparison cannot tell "never
  /// left" from "left and came back", so in-flight sends pin this instead.
  int _sessionGeneration = 0;

  /// Session the next send targets. Learned from `initialSessionId`, from the
  /// `chat.send` ack, or from the first streamed delta.
  String? get sessionId => _sessionId;

  set sessionId(String? value) {
    if (_sessionId == value) return;
    _sessionGeneration++;
    // Park the outgoing draft before switching: the listener would otherwise
    // write it under the incoming session id.
    if (_input.text.isNotEmpty) _drafts.write(_sessionId ?? '', _input.text);
    _sessionId = value;
    _restoring = true;
    _input.clear();
    _restoring = false;
    unawaited(restoreDraft());
    _notify();
  }

  bool _sending = false;
  bool _preparing = false;

  /// Send that currently owns the Stop lock. Pinned so Stop cancels its turn
  /// even after the user switches sessions, and cleared on finish/cancel/fail
  /// so a late ack cannot unlock a newer turn.
  String? _activeSendSessionId;
  int? _activeSendGeneration;

  /// Message id of the turn that owns the Stop lock. Bound only by the owning
  /// send's ack; deltas and terminal frames never bind, so a late frame from an
  /// older turn cannot clear the lock of a newer one.
  String? _activeTurnId;

  /// Monotonic send token. Same-session cancel/resend leaves the session
  /// generation unchanged, so the newest send is identified by this instead.
  int _sendSerial = 0;

  /// Non-terminal deltas that beat the owning ack. Bounded so a replay cannot
  /// grow without limit; keyed by message id and flushed in arrival order when
  /// the matching ack binds the turn.
  static const int _maxEarlyFrames = 64;
  final List<Map<String, dynamic>> _earlyFrames = <Map<String, dynamic>>[];

  /// Exact (seq,index) stamps already buffered per mid. A re-published frame
  /// must not consume one of the bounded slots; distinct out-of-order stamps
  /// are kept so the replay sort can still restore wire order.
  final Map<String, Set<String>> _earlyStampKeys = <String, Set<String>>{};

  /// Terminals that beat their ack, keyed by message id. Unlike deltas these
  /// survive the delta cap: a final arriving as frame #65 must still release
  /// Stop. Keying by mid keeps a late terminal from a cancelled older turn from
  /// evicting the newer turn's terminal; same-mid repeats stay last-wins so a
  /// cancelled-then-complete pair finalizes once.
  static const int _maxEarlyTerminals = 8;
  final Map<String, Map<String, dynamic>> _earlyTerminals =
      <String, Map<String, dynamic>>{};

  static bool _isTerminalFrame(Map<String, dynamic> data) =>
      isTerminalTokenFrame(data);

  /// Screen sink for buffered frames, invoked in order once a turn binds.
  void Function(Map<String, dynamic> frame)? onEarlyFrame;

  String? _error;
  bool _disposed = false;

  // Read-only mirror of the daemon-owned selection. It is refreshed from
  // `settings.get('chat-provider')` when context settings load and before
  // each send; there is no local persistence in the client.
  String _activeProvider = '';
  String _activeModel = '';

  /// Card-owned persona sections for the next send. Null on legacy daemons
  /// (no card selected or no `cards.get` verb), which keeps the old payload.
  Map<String, dynamic>? _persona;

  /// Card id [_persona] was derived from. Non-null even when the persona is
  /// null, so a card that yields no sections is not re-read on every send.
  /// Invalidation is the next send's `settings.get('cards')` returning a
  /// different id; no-id and card-read failures clear both fields.
  String? _personaCardId;

  /// Provider id selected on the daemon for chat sends (empty = automatic).
  String get activeProvider => _activeProvider;

  /// Model id selected on the daemon for chat sends (empty = provider default).
  String get activeModel => _activeModel;

  /// A turn is in flight: the text field is locked and the button is Stop.
  bool get isComposing => _sending;

  /// Stop also owns the local preparation phase, before a daemon turn exists.
  bool get canStop => _sending;

  /// Last send/cancel failure, or null. The view renders it verbatim.
  String? get error => _error;

  /// Fired synchronously when the draft is committed, before the RPC runs: the
  /// view appends the user's bubble so it lands ahead of the first delta.
  void Function(String text)? onMessageCommitted;

  void clearError() {
    if (_error == null) return;
    _error = null;
    _notify();
  }

  /// Load context settings and the daemon-owned active selection. Ignores
  /// failures: an unreachable selection RPC leaves automatic selection intact.
  Future<void> loadContextSettings() async {
    final generation = ++_settingsGeneration;
    final serial = _sendSerial;
    try {
      final settings = await _client.settingsGet('chat');
      if (_disposed || generation != _settingsGeneration) return;
      _contextSettings = settings;
      _notify();
    } catch (_) {
      // The provider selection can still refresh independently.
    }
    if (_disposed || generation != _settingsGeneration || serial != _sendSerial) {
      return;
    }
    await _refreshActiveSelection();
  }

  Future<void> _refreshActiveSelection() async {
    final serial = _sendSerial;
    final generation = _settingsGeneration;
    try {
      final settings = await _client.settingsGet('chat-provider');
      if (_disposed || serial != _sendSerial || generation != _settingsGeneration) {
        return;
      }
      _activeProvider = (settings['activeProvider'] ?? '').toString();
      _activeModel = (settings['activeModel'] ?? '').toString();
      _notify();
    } catch (_) {
      // The daemon still resolves selection on send; keep the last mirror.
    }
  }

  bool _ownsPreparation(int serial) =>
      !_disposed && _sending && _preparing && serial == _sendSerial;

  /// Read the active card from the daemon's own selection and card store.
  /// Best-effort: an older daemon without these reads keeps the legacy payload.
  /// The selection read stays per-send; the card document is cached by id so
  /// repeated sends on the same card do not re-fetch it.
  Future<void> _refreshPersona(int serial) async {
    try {
      final settings = await _client.settingsGet('cards');
      if (!_ownsPreparation(serial)) return;
      final id = settings['activeCardId'] ?? settings['active_card_id'];
      if (id is! String || id.isEmpty) {
        _persona = null;
        _personaCardId = null;
        return;
      }
      if (id == _personaCardId) return;
      final card = await _client.cardsGet(id);
      if (!_ownsPreparation(serial)) return;
      _persona = personaFromCardDocument(card);
      _personaCardId = id;
    } on Object {
      if (!_ownsPreparation(serial)) return;
      _persona = null;
      _personaCardId = null;
    }
  }

  /// True only when [id] is the turn that currently owns the Stop lock.
  /// Pure: callers use it to gate transcript mutation and [finishTurn] so a
  /// stale or unattributed frame can never touch a newer turn.
  bool isActiveTurn(String id) =>
      !_disposed && _sending && id.isNotEmpty && _activeTurnId == id;

  /// Buffer a pre-ack frame: terminals are keyed by mid (bounded, with the
  /// oldest distinct mid evicted at cap), deltas keep their own global cap.
  /// Returns true when the frame was consumed and must not be processed
  /// further by the caller.
  bool bufferEarlyFrame(String mid, Map<String, dynamic> data) {
    if (_disposed || !_sending || mid.isEmpty || _activeTurnId != null) {
      return false;
    }
    final frame = <String, dynamic>{
      'mid': mid,
      'data': Map<String, dynamic>.from(data),
      // Wire stamps ride in `data`; keep them on the wrapper too so replay can
      // order and dedup a burst without re-reading the copied payload.
      'seq': data['seq'] is int ? data['seq'] : null,
      'index': data['index'] is int ? data['index'] : null,
    };
    // A terminal is retained even at the delta cap: dropping it would leave
    // Stop latched forever because no later frame can finalize the turn.
    if (_isTerminalFrame(data)) {
      // Same-mid repeats are last-wins. A newcomer at the cap evicts the
      // oldest distinct mid: dropping the newcomer could strand the turn that
      // actually owns the Stop lock.
      if (!_earlyTerminals.containsKey(mid) &&
          _earlyTerminals.length >= _maxEarlyTerminals) {
        _earlyTerminals.remove(_earlyTerminals.keys.first);
      }
      _earlyTerminals[mid] = frame;
      return true;
    }
    // A duplicate stamp is a bus replay: refuse it before the cap check so it
    // cannot crowd out a genuinely new token. Unstamped frames (older daemons
    // and fakes) bypass, just as they do in the screen's apply-time gate.
    final seq = frame['seq'] as int?;
    final index = frame['index'] as int?;
    final stampKey = seq == null && index == null ? null : '$seq/$index';
    final keys = stampKey == null
        ? null
        : _earlyStampKeys.putIfAbsent(mid, () => <String>{});
    if (stampKey != null && keys!.contains(stampKey)) return false;

    if (_earlyFrames.length >= _maxEarlyFrames) {
      // Keep the global cap, but let the arriving turn in: evict the oldest
      // frame from a different mid so stale deltas cannot crowd its text out.
      final victim = _earlyFrames.indexWhere((queued) => queued['mid'] != mid);
      if (victim < 0) return false;
      final evicted = _earlyFrames.removeAt(victim);
      // Free the evicted frame's stamp: a bus re-publish of that token (e.g.
      // after a reconnect) must be accepted again. Only that one key goes —
      // stamps of still-buffered frames from the same mid stay deduped.
      final evictedMid = evicted['mid'] as String?;
      final evictedSeq = evicted['seq'] as int?;
      final evictedIndex = evicted['index'] as int?;
      if (evictedMid != null && (evictedSeq != null || evictedIndex != null)) {
        final evictedKeys = _earlyStampKeys[evictedMid];
        if (evictedKeys != null) {
          evictedKeys.remove('$evictedSeq/$evictedIndex');
          if (evictedKeys.isEmpty) _earlyStampKeys.remove(evictedMid);
        }
      }
    }
    if (stampKey != null) keys!.add(stampKey);
    _earlyFrames.add(frame);
    return true;
  }

  void _clearEarlyFrames() {
    _earlyFrames.clear();
    _earlyTerminals.clear();
    _earlyStampKeys.clear();
  }

  void _flushEarlyFrames(String boundId) {
    final sink = onEarlyFrame;
    final pending = List<Map<String, dynamic>>.from(_earlyFrames);
    final terminals = Map<String, Map<String, dynamic>>.from(_earlyTerminals);
    _clearEarlyFrames();
    if (sink == null) return;

    // A pre-ack burst can be replayed out of order and duplicated by the bus.
    // Frames from any other (stale) turn are discarded, never replayed.
    final bound =
        <({int order, int? seq, int? index, Map<String, dynamic> data})>[];
    for (var i = 0; i < pending.length; i++) {
      final frame = pending[i];
      if (frame['mid'] != boundId) continue;
      bound.add((
        order: i,
        seq: frame['seq'] as int?,
        index: frame['index'] as int?,
        data: frame['data'] as Map<String, dynamic>,
      ));
    }
    // Sort by wire order before deduping: filtering in arrival order would
    // strand an early token when a later seq reaches the sink first. Total
    // order: stamped frames sort by (seq,index) and precede unstamped frames,
    // which keep FIFO. Comparing one null against one number by arrival is
    // non-transitive for a mixed burst (seq 5 / null / seq 3), so nulls get an
    // explicit rank.
    int rank(int? value) => value == null ? 1 : 0;
    bound.sort((a, b) {
      final bySeqRank = rank(a.seq).compareTo(rank(b.seq));
      if (bySeqRank != 0) return bySeqRank;
      if (a.seq != null && a.seq != b.seq) {
        return a.seq!.compareTo(b.seq!);
      }
      final byIndexRank = rank(a.index).compareTo(rank(b.index));
      if (byIndexRank != 0) return byIndexRank;
      if (a.index != null && a.index != b.index) {
        return a.index!.compareTo(b.index!);
      }
      return a.order.compareTo(b.order);
    });
    int? lastSeq;
    int? lastIndex;
    for (final frame in bound) {
      if (_disposed) return;
      // Same monotonic rule as the screen's live token sink.
      final seq = frame.seq;
      final index = frame.index;
      if (seq != null && lastSeq != null && seq <= lastSeq) continue;
      if (index != null && lastIndex != null && index <= lastIndex) continue;
      if (seq != null) lastSeq = seq;
      if (index != null) lastIndex = index;
      sink(frame.data);
    }
    // Replay the owning terminal last (finalize after text), keyed by mid so a
    // stale terminal cannot release a newer turn's Stop lock.
    final terminal = terminals[boundId];
    if (terminal != null && !_disposed) {
      sink(terminal['data'] as Map<String, dynamic>);
    }
  }

  /// The daemon's final delta (or a cancel): the turn is over, so Stop goes
  /// back to Send. A [turnId] must match the turn that owns the lock; no-arg
  /// callers (history reconciliation) finish the current turn unconditionally.
  void finishTurn({String? turnId}) {
    if (!_sending) return;
    if (turnId != null && turnId.isNotEmpty && _activeTurnId != turnId) return;
    _preparing = false;
    _sending = false;
    _activeTurnId = null;
    _clearEarlyFrames();
    _activeSendSessionId = null;
    _activeSendGeneration = null;
    _notify();
  }

  void addAttachment(
    String type,
    String url, {
    Uint8List? bytes,
    String? mimeType,
    String? fileName,
  }) {
    if (!{'image', 'audio'}.contains(type)) return;
    if (url.trim().isEmpty) return;
    attachments.add(
      ChatComposerAttachment(
        type: type,
        url: url,
        bytes: bytes,
        mimeType: mimeType,
        fileName: fileName,
      ),
    );
    _notify();
  }

  void removeAttachmentAt(int index) {
    if (index < 0 || index >= attachments.length) return;
    attachments.removeAt(index);
    _notify();
  }

  /// Walk back through previously sent texts. Returns true only when the draft
  /// actually changed, so the view can consume the arrow key.
  bool recallPrevious() {
    if (_sentTexts.isEmpty) return false;
    final next = _recallIndex + 1;
    if (next >= _sentTexts.length) return false;
    _recallIndex = next;
    _showRecalled(_sentTexts[_sentTexts.length - 1 - next]);
    return true;
  }

  /// Walk forward, past the newest entry back to an empty draft. Returns true
  /// only when a recall step (including the final clear) happened.
  bool recallNext() {
    if (_recallIndex < 0) return false;
    final next = _recallIndex - 1;
    if (next < 0) {
      _recallIndex = -1;
      _input.clear();
      _input.selection = const TextSelection.collapsed(offset: 0);
      return true;
    }
    _recallIndex = next;
    _showRecalled(_sentTexts[_sentTexts.length - 1 - next]);
    return true;
  }

  void _showRecalled(String text) {
    _input.text = text;
    _input.selection = TextSelection.collapsed(offset: text.length);
  }

  /// Appends a committed send, deduped against the newest entry. Returns
  /// whether a new entry was appended so a failed RPC can roll it back.
  bool _rememberSentText(String text) {
    // A repeated send still leaves recall at the newest entry; resetting here
    // (rather than after the dedupe check) prevents a stuck index.
    _recallIndex = -1;
    if (_sentTexts.isNotEmpty && _sentTexts.last == text) return false;
    _sentTexts.add(text);
    return true;
  }

  /// Evict only after the RPC succeeds, so a failed 51st send cannot shrink
  /// history to 49 entries.
  void _commitSentText() {
    if (_sentTexts.length > _maxSentTexts) _sentTexts.removeAt(0);
  }

  void _forgetSentText({required bool appended, required String text}) {
    if (appended && _sentTexts.isNotEmpty && _sentTexts.last == text) {
      _sentTexts.removeLast();
    }
  }

  /// Build the daemon `AttachmentDescriptor` wire objects for queued images,
  /// or set the user-facing [error] and return null when the send must be
  /// refused: any non-image attachment, a non-allowlisted MIME type, or
  /// bytes/count/filename/URL over the daemon bounds. Refusal never
  /// truncates: the draft and attachments stay intact for the user to fix.
  ///
  /// Key order mirrors the golden fixture (`mimeType`, `data`, `fileName`,
  /// `url`); `url`/`fileName` are omitted when absent so the wire matches
  /// the daemon's `skip_serializing_if = "Option::is_none"`.
  List<Map<String, dynamic>>? _buildAttachmentPayload() {
    if (attachments.isEmpty) return null;
    if (attachments.length > maxAttachmentCount) {
      _fail('Too many attachments. Send at most $maxAttachmentCount images.');
      return null;
    }
    var totalBytes = 0;
    final payload = <Map<String, dynamic>>[];
    for (final attachment in attachments) {
      if (attachment.type != 'image' || attachment.bytes == null) {
        _fail(
          'Attachments are not supported by the daemon yet. Remove the '
          'attachment to send this message.',
        );
        return null;
      }
      final mimeType =
          attachment.mimeType?.toLowerCase() ??
          (attachment.fileName == null
              ? null
              : _mimeTypeForFileName(attachment.fileName!));
      if (mimeType == null || !allowedAttachmentMimeTypes.contains(mimeType)) {
        _fail(
          'Attachments are not supported by the daemon yet. Remove the '
          'attachment to send this message.',
        );
        return null;
      }
      if (attachment.bytes!.length > maxAttachmentBytes) {
        _fail('Attachment is too large to send.');
        return null;
      }
      totalBytes += attachment.bytes!.length;
      if (totalBytes > maxAttachmentTotalBytes) {
        _fail('Attachments are too large to send.');
        return null;
      }
      final fileName = attachment.fileName;
      if (fileName != null &&
          utf8.encode(fileName).length > maxAttachmentFileNameBytes) {
        _fail('Attachment file name is too long.');
        return null;
      }
      if (utf8.encode(attachment.url).length > maxAttachmentUrlBytes) {
        _fail('Attachment URL is too long.');
        return null;
      }
      payload.add(<String, dynamic>{
        'mimeType': mimeType,
        'data': base64Encode(attachment.bytes!),
        if (fileName != null) 'fileName': fileName,
        'url': attachment.url,
      });
    }
    return payload;
  }

  /// Commit the draft as a `chat.send` turn.
  ///
  /// Returns the acked message id, or null when no turn was started (empty
  /// draft, refused attachments, already composing, disconnected, or the
  /// RPC failed). The ack is early: the turn is still streaming, so
  /// [isComposing] stays true until a final delta, a cancel ack or an error.
  Future<String?> handleSend() async {
    if (_sending) return null;
    final attachmentPayload = _buildAttachmentPayload();
    if (attachmentPayload == null && attachments.isNotEmpty) return null;
    final draft = _input.text;
    final text = draft.trim();
    if (text.isEmpty &&
        (attachmentPayload == null || attachmentPayload.isEmpty)) {
      return null;
    }
    // A session switch during the RPC must not file a restored draft under the
    // session the user is now looking at. Pin the key the text was sent from.
    final draftKey = _draftKey;
    // The persona refresh below awaits card reads; a session switch during
    // those awaits must not re-target this already-started turn.
    final sendSessionId = _sessionId;
    final sendGeneration = _sessionGeneration;
    if (!_client.snapshot.isConnected) {
      _fail('Not connected to the daemon.');
      return null;
    }
    _error = null;
    _sending = true;
    _preparing = true;
    _activeSendSessionId = sendSessionId;
    _activeSendGeneration = sendGeneration;
    _activeTurnId = null;
    final sendSerial = ++_sendSerial;
    _clearEarlyFrames();
    _notify();
    await _refreshActiveSelection();
    if (!_ownsPreparation(sendSerial)) return null;
    await _refreshPersona(sendSerial);
    if (!_ownsPreparation(sendSerial)) return null;

    // Keep the original draft intact until dispatch. A session switch parks
    // it under the original key and must never commit a bubble in the new tab.
    _preparing = false;
    final appendedToRecall = _rememberSentText(text);
    if (_draftKey == draftKey && _input.text == draft) {
      _input.clear();
    } else if (_drafts.read(draftKey) == draft) {
      _drafts.write(draftKey, '');
    }
    if (_sessionGeneration == sendGeneration) onMessageCommitted?.call(text);
    _notify();
    try {
      final persona = _persona;
      // Legacy clients must round-trip: no card means no new wire field,
      // and attachments stay absent on text-only sends.
      final ack = await _client.chatSend(
        sessionId: sendSessionId ?? '',
        content: text,
        genUi: true,
        persona: persona,
        attachments: attachmentPayload,
        toolsEnabled: true,
      );
      // ChatSendReply is serde camelCase on the wire (sessionId/messageId);
      // snake_case here left the session unset so Stop cancelled nothing.
      final sid = ack.sessionId;
      final mid = ack.messageId;
      if (_disposed || sendSerial != _sendSerial || !_sending) return mid;
      // A first delta teaches a no-session chat the ack's own id, so that
      // adoption is not a switch. A deliberately chosen different session is,
      // even when the send had no pinned session id.
      final staleTurn = sendSessionId != null
          ? _sessionGeneration != sendGeneration
          : (_sessionId != null && _sessionId != sid);
      if (!staleTurn) {
        if (sid.isNotEmpty) _sessionId = sid;
        // Bind only the newest send's ack. The serial rejects an earlier
        // turn's late ack regardless of ack arrival order.
        if (mid.isNotEmpty) {
          _activeTurnId = mid;
          _flushEarlyFrames(mid);
        }
      } else if (_activeSendGeneration == sendGeneration) {
        // The screen drops that session's deltas, so no terminal frame will
        // call finishTurn. Release the lock only while this send owns it; a
        // newer turn (stopped and re-sent) must keep its own Stop state.
        _sending = false;
        _activeSendSessionId = null;
        _activeSendGeneration = null;
        _activeTurnId = null;
        _clearEarlyFrames();
        unawaited(restoreDraft());
      }
      if (attachmentPayload != null && attachmentPayload.isNotEmpty) {
        attachments.clear();
      }
      _commitSentText();
      _notify();
      return mid;
    } on Object catch (e) {
      if (_disposed || sendSerial != _sendSerial || !_sending) return null;
      _forgetSentText(appended: appendedToRecall, text: text);
      _fail(
        e is DaemonClientException ? e.message : 'Could not send message: $e',
        draft: draft,
        draftKey: draftKey,
      );
      return null;
    }
  }

  /// Stop the in-flight turn via the daemon's `chat.cancel` verb.
  ///
  /// Returns false when the cancel RPC failed, so the caller can keep the open
  /// turn intact.
  Future<bool> stopGeneration() async {
    _error = null;
    if (_preparing) {
      // No RPC has started. Invalidate it synchronously, even if another
      // send begins before the old settings or card read completes.
      finishTurn();
      if (_input.text.isEmpty) unawaited(restoreDraft());
      return true;
    }
    _notify();
    final session = _activeSendSessionId ?? _sessionId ?? '';
    // The session generation does not change on a same-session cancel/resend,
    // so the send serial is the ownership token across the await.
    final serial = _sendSerial;
    try {
      final cancelled = await _client.cancelChat(session);
      if (_disposed) return false;
      // A new send took the Stop lock while cancelChat was in flight; its ack
      // must not clear the newer turn's lock.
      if (_sendSerial != serial) return true;
      _sending = false;
      _activeSendSessionId = null;
      _activeSendGeneration = null;
      _activeTurnId = null;
      _clearEarlyFrames();
      if (!cancelled) _error = 'No active turn to cancel.';
      _notify();
      return true;
    } on DaemonClientException catch (e) {
      if (_disposed) return false;
      _error = e.message;
      _notify();
      return false;
    }
  }

  void _fail(String message, {String? draft, String? draftKey}) {
    _error = message;
    _sending = false;
    _activeSendSessionId = null;
    _activeSendGeneration = null;
    _activeTurnId = null;
    _clearEarlyFrames();
    if (draft != null) {
      final key = draftKey ?? _draftKey;
      if (key == _draftKey) {
        // Restore the field only while it still belongs to this session. The
        // listener is suppressed so the draft is filed once, under [key].
        _restoring = true;
        _input.text = draft;
        _restoring = false;
      }
      // A session switch mid-RPC must not put the old text in the new field,
      // nor file it under the new session: persist to the send's own key.
      _drafts.write(key, draft);
    }
    _notify();
  }

  void _notify() {
    if (_disposed) return;
    notifyListeners();
  }

  @override
  void dispose() {
    _disposed = true;
    _input.removeListener(_onDraftChanged);
    _drafts.write(_draftKey, _input.text);
    _drafts.flush();
    attachments.clear();
    _sentTexts.clear();
    _recallIndex = -1;
    _activeTurnId = null;
    _clearEarlyFrames();
    onEarlyFrame = null;
    _input.dispose();
    super.dispose();
  }
}
