// SPDX-License-Identifier: MIT

import 'dart:convert';
import 'dart:typed_data';

import 'package:file_picker/file_picker.dart';
import 'package:material_ui/material_ui.dart';

import '../../daemon_client/daemon_client.dart';

/// A file selected for import. This small value object decouples the native
/// file picker from tests, which can provide bytes directly.
class CardFileSelection {
  const CardFileSelection({required this.name, required this.bytes});

  final String name;
  final Uint8List bytes;
}

class CardsScreen extends StatefulWidget {
  const CardsScreen({
    super.key,
    required this.client,
    this.pickCardFile,
    this.exportSaver,
    this.initialCardId,
  });
  final DaemonClient client;
  final Future<CardFileSelection?> Function()? pickCardFile;

  /// Saves exported JSON and returns its location, or null when canceled.
  /// The default uses the native picker, which writes the supplied UTF-8 bytes.
  final Future<String?> Function(String suggestedFileName, String jsonPayload)?
  exportSaver;

  /// Card to open on arrival (the `cardId` query param of a deep link). Empty
  /// or unknown ids leave the list view as before.
  final String? initialCardId;

  @override
  State<CardsScreen> createState() => _CardsScreenState();
}

class _CardsScreenState extends State<CardsScreen> {
  final TextEditingController _importController = TextEditingController();
  final TextEditingController _nameController = TextEditingController();
  final TextEditingController _documentController = TextEditingController();

  final TextEditingController _descriptionController = TextEditingController();
  final TextEditingController _systemPromptController = TextEditingController();
  final TextEditingController _personalityController = TextEditingController();
  final TextEditingController _scenarioController = TextEditingController();
  final TextEditingController _greetingsController = TextEditingController();
  final TextEditingController _maxTokensController = TextEditingController();
  final TextEditingController _temperatureController = TextEditingController();
  final TextEditingController _topPController = TextEditingController();
  final TextEditingController _contextWidthController = TextEditingController();
  final TextEditingController _compactionStrategyController =
      TextEditingController();
  List<Map<String, dynamic>> _cards = const <Map<String, dynamic>>[];
  Object? _cardCursor;
  bool _cardsTruncated = false;
  bool _loadingMore = false;
  int _loadGeneration = 0;
  Map<String, dynamic>? _detail;
  ({String id, bool liked, bool bookmarked})? _metadata;
  bool _metadataBusy = false;
  bool _busy = false;
  List<Map<String, dynamic>> _outfits = const <Map<String, dynamic>>[];
  String? _activeOutfitId;
  String? _error;
  String? _status;

  void _setBusy(bool busy) {
    setState(() => _busy = busy);
  }

  @override
  void initState() {
    super.initState();
    _initialize();
  }

  /// Load the list first so the target can reuse the same `_open` seam as a
  /// row tap; a failed load still leaves the rest of the screen usable.
  Future<void> _initialize() async {
    await _load();
    final target = widget.initialCardId;
    if (target != null && target.isNotEmpty && mounted) {
      await _open(target);
    }
  }

  @override
  void dispose() {
    _importController.dispose();
    _nameController.dispose();
    _documentController.dispose();
    _descriptionController.dispose();
    _systemPromptController.dispose();
    _personalityController.dispose();
    _scenarioController.dispose();
    _greetingsController.dispose();
    _maxTokensController.dispose();
    _temperatureController.dispose();
    _topPController.dispose();
    _contextWidthController.dispose();
    _compactionStrategyController.dispose();
    super.dispose();
  }

  Future<void> _load() async {
    final generation = ++_loadGeneration;
    _setBusy(true);
    setState(() => _error = null);
    try {
      final page = await widget.client.cardsListPage();
      if (mounted && generation == _loadGeneration) {
        setState(() {
          _cards = page.items.toList();
          _cardsTruncated = page.truncated;
          _cardCursor = page.nextCursor;
          _loadingMore = false;
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted && generation == _loadGeneration) {
        setState(() => _error = e.message);
      }
    } finally {
      if (mounted && generation == _loadGeneration) {
        setState(() => _busy = false);
      }
    }
  }

  Future<void> _loadMore() async {
    final cursor = _cardCursor;
    final generation = _loadGeneration;
    if (cursor == null || _loadingMore) return;
    setState(() => _loadingMore = true);
    try {
      final page = await widget.client.cardsListPage(cursor: cursor);
      if (!mounted || generation != _loadGeneration) return;
      setState(() {
        _cardsTruncated = page.truncated;
        _cardCursor = page.nextCursor;
        _cards.addAll(page.items);
      });
    } on DaemonClientException catch (e) {
      if (mounted && generation == _loadGeneration) {
        setState(() => _error = e.message);
      }
    } finally {
      if (mounted && generation == _loadGeneration) {
        setState(() => _loadingMore = false);
      }
    }
  }

  Future<void> _open(String id, {bool clearStatus = true}) async {
    _setBusy(true);
    setState(() {
      _error = null;
      if (clearStatus) _status = null;
    });
    try {
      final fetched = await widget.client.cardsGet(id);
      // The daemon stores the document verbatim (no id inside it); the list
      // row's id is the only join key, so stamp it onto the detail map.
      final card = fetched == null
          ? null
          : <String, dynamic>{...fetched, 'id': id};
      final metadata = await widget.client.cardsMetadata(id);
      if (mounted) {
        setState(() {
          _detail = card;
          _metadata = metadata;
          _metadataBusy = false;
          _outfits =
              _outfitList(card)?.whereType<Map<String, dynamic>>().toList() ??
              const [];
          _activeOutfitId = _initialActiveOutfit(_outfits);
          _nameController.text = card?['name'] is String
              ? card!['name'] as String
              : '';
          _documentController.text = card == null ? '' : jsonEncode(card);
          _populateTypedFields(card);
        });
      }
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _setMetadata({
    required bool liked,
    required bool bookmarked,
  }) async {
    final current = _metadata;
    if (current == null || current.id.isEmpty) return;
    // Each open installs a fresh detail map, even when revisiting the same id.
    final selection = _detail;
    setState(() {
      _metadataBusy = true;
      _error = null;
    });
    try {
      final metadata = await widget.client.cardsMetadataSet(
        current.id,
        liked: liked,
        bookmarked: bookmarked,
      );
      if (mounted && identical(selection, _detail)) {
        setState(() => _metadata = metadata);
      }
    } on DaemonClientException catch (e) {
      if (mounted && identical(selection, _detail)) {
        setState(() => _error = e.message);
      }
    } finally {
      if (mounted && identical(selection, _detail)) {
        setState(() => _metadataBusy = false);
      }
    }
  }

  List<dynamic>? _outfitList(Map<String, dynamic>? card) {
    if (card == null) return null;
    final outfits = _airiExtensions(card)?['outfits'] ?? card['outfits'];
    return outfits is List ? outfits : null;
  }

  String? _initialActiveOutfit(List<Map<String, dynamic>> outfits) {
    for (final outfit in outfits) {
      if (outfit['defaultEnabled'] == true) {
        final id = outfit['id'];
        if (id is String && id.isNotEmpty) return id;
      }
    }
    if (outfits.isNotEmpty) {
      final id = outfits.first['id'];
      if (id is String && id.isNotEmpty) return id;
    }
    return null;
  }

  Future<void> _selectOutfit(String? id) async {
    if (_busy || id == null || id.isEmpty) return;
    final cardId = _detail?['id'];
    if (cardId is! String || cardId.isEmpty) return;
    final document = _decodeDocument(_documentController.text);
    if (document == null) return;
    final draftOutfits = _outfitList(document);
    if (_outfitList(_detail)?.length != _outfits.length ||
        draftOutfits == null ||
        draftOutfits.any((o) => o is! Map<String, dynamic>) ||
        draftOutfits.where((o) => o['id'] == id).length != 1 ||
        _outfits.where((o) => o['id'] == id).length != 1) {
      setState(() {
        _error = 'Fix and save the outfit list before selecting an outfit.';
      });
      return;
    }
    // Serialize against Open and Save. Only persist the selected flags here,
    // keeping unsaved JSON edits local until the user explicitly saves them.
    setState(() {
      _busy = true;
      _error = null;
      _status = null;
    });
    try {
      final applied = await widget.client.cardsOutfitsSet(cardId, [
        for (final outfit in _outfits)
          {...outfit, 'defaultEnabled': outfit['id'] == id},
      ]);
      if (!mounted) return;
      setState(() {
        _outfits = applied;
        _activeOutfitId = _initialActiveOutfit(applied);
        for (final outfit in draftOutfits.whereType<Map<String, dynamic>>()) {
          outfit['defaultEnabled'] = outfit['id'] == _activeOutfitId;
        }
        _documentController.text = jsonEncode(document);
        _status = 'Selected outfit "$_activeOutfitId"';
      });
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// Parses the import field as a card document. A bare JSON object is the
  /// card; a `{"card": …, "pngBase64": …}` envelope is accepted too, matching
  /// what the daemon's `cards.import` takes.
  ({Map<String, dynamic>? card, String? pngBase64})? _parseImport() {
    final raw = _importController.text.trim();
    if (raw.isEmpty) return null;
    final Object? decoded;
    try {
      decoded = jsonDecode(raw);
    } on FormatException {
      return null;
    }
    if (decoded is! Map<String, dynamic>) return null;
    return _decodeImportObject(decoded);
  }

  /// Shared handling for a decoded import object, whether it came from the
  /// text field or a `.json` file.
  ({Map<String, dynamic>? card, String? pngBase64}) _decodeImportObject(
    Map<String, dynamic> decoded,
  ) {
    final png = decoded['pngBase64'];
    if (png is String) return (card: null, pngBase64: png);
    final nested = decoded['card'];
    final card = nested is Map<String, dynamic> ? nested : decoded;
    return (card: card, pngBase64: null);
  }

  Future<CardFileSelection?> _pickCardFile() async {
    final file = await FilePicker.pickFile(
      dialogTitle: 'Import a card (.png or .json)',
      type: FileType.custom,
      allowedExtensions: const <String>['json', 'png'],
    );
    if (file == null) return null;
    return CardFileSelection(name: file.name, bytes: await file.readAsBytes());
  }

  Future<void> _importFile() async {
    final CardFileSelection? selection;
    try {
      selection = await (widget.pickCardFile ?? _pickCardFile).call();
    } on Object catch (e) {
      if (mounted) setState(() => _error = 'Could not read the card file: $e');
      return;
    }
    if (selection == null || !mounted) return;
    final ({Map<String, dynamic>? card, String? pngBase64}) parsed;
    if (selection.name.toLowerCase().endsWith('.png')) {
      parsed = (card: null, pngBase64: base64Encode(selection.bytes));
    } else {
      final Object? decoded;
      try {
        decoded = jsonDecode(utf8.decode(selection.bytes));
      } on FormatException {
        if (mounted) {
          setState(() => _error = 'The selected file is not valid JSON.');
        }
        return;
      }
      if (decoded is! Map<String, dynamic>) {
        if (mounted) {
          setState(
            () => _error = 'The selected file must contain a JSON object.',
          );
        }
        return;
      }
      parsed = _decodeImportObject(decoded);
    }
    await _runImport(parsed);
  }

  Future<void> _import() async {
    final parsed = _parseImport();
    if (parsed == null) {
      setState(() => _error = 'Paste a JSON card object to import.');
      return;
    }
    await _runImport(parsed);
  }

  Future<void> _runImport(
    ({Map<String, dynamic>? card, String? pngBase64}) parsed,
  ) async {
    _setBusy(true);
    setState(() {
      _error = null;
      _status = null;
    });
    try {
      final result = await widget.client.cardsImport(
        card: parsed.card,
        pngBase64: parsed.pngBase64,
      );
      if (!mounted) return;
      setState(() {
        _status = result.renamed
            ? 'Imported "${result.name}" as ${result.id} (renamed)'
            : 'Imported "${result.name}" as ${result.id}';
        _importController.clear();
      });
      await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// Decodes a JSON object from [raw], setting an error and returning null when
  /// it is missing, malformed, or not an object.
  Map<String, dynamic>? _decodeDocument(String raw) {
    if (raw.isEmpty) {
      setState(() => _error = 'A JSON document is required.');
      return null;
    }
    final Object? decoded;
    try {
      decoded = jsonDecode(raw);
    } on FormatException {
      setState(() => _error = 'The document is not valid JSON.');
      return null;
    }
    if (decoded is! Map<String, dynamic>) {
      setState(() => _error = 'The document must be a JSON object.');
      return null;
    }
    return decoded;
  }

  Future<void> _create() async {
    final name = _nameController.text.trim();
    final raw = _documentController.text.trim();
    if (name.isEmpty) {
      setState(() => _error = 'A name is required.');
      return;
    }
    if (raw.isEmpty) {
      setState(() => _error = 'A name and a JSON document are required.');
      return;
    }
    final Map<String, dynamic>? decoded = _decodeDocument(raw);
    if (decoded == null) return;
    _setBusy(true);
    setState(() {
      _error = null;
      _status = null;
    });
    try {
      final result = await widget.client.cardsCreate(
        name: name,
        document: decoded,
      );
      if (!mounted) return;
      setState(() {
        _status = 'Created "${result.name}" as ${result.id}';
        _nameController.clear();
        _documentController.clear();
      });
      await _load();
      await _open(result.id, clearStatus: false);
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Map<String, dynamic> _identityTarget(Map<String, dynamic> doc) {
    final data = doc['data'];
    if (data is Map<String, dynamic>) return data;
    return doc;
  }

  Map<String, dynamic>? _airiExtensions(Map<String, dynamic>? card) {
    if (card == null) return null;
    final targets = <Map<String, dynamic>>[];
    final data = card['data'];
    if (data is Map<String, dynamic>) targets.add(data);
    targets.add(card);
    for (final t in targets) {
      final ext = t['extensions'];
      if (ext is Map<String, dynamic>) {
        final airi = ext['airi'];
        if (airi is Map<String, dynamic>) return airi;
      }
    }
    return null;
  }

  String _readString(Map<String, dynamic>? card, List<String> keys) {
    if (card == null) return '';
    final targets = <Map<String, dynamic>>[];
    final data = card['data'];
    if (data is Map<String, dynamic>) targets.add(data);
    targets.add(card);
    for (final t in targets) {
      for (final key in keys) {
        final v = t[key];
        if (v is String) return v;
      }
    }
    return '';
  }

  String _firstMessage(Map<String, dynamic>? card) {
    if (card == null) return '';
    final targets = <Map<String, dynamic>>[];
    final data = card['data'];
    if (data is Map<String, dynamic>) targets.add(data);
    targets.add(card);
    for (final t in targets) {
      for (final key in const <String>[
        'first_mes',
        'firstMes',
        'firstMessage',
      ]) {
        final v = t[key];
        if (v is String) return v;
      }
      for (final key in const <String>['greetings']) {
        final v = t[key];
        if (v is List && v.isNotEmpty && v.first is String) {
          return v.first as String;
        }
        if (v is String) return v;
      }
    }
    return '';
  }

  void _populateTypedFields(Map<String, dynamic>? card) {
    _descriptionController.text = _readString(card, const <String>[
      'description',
    ]);
    _systemPromptController.text = _readString(card, const <String>[
      'systemPrompt',
      'system_prompt',
    ]);
    _personalityController.text = _readString(card, const <String>[
      'personality',
    ]);
    _scenarioController.text = _readString(card, const <String>['scenario']);
    _greetingsController.text = _firstMessage(card);
    final airi = _airiExtensions(card);
    final generation = airi == null ? null : airi['generation'];
    final known = generation is Map<String, dynamic>
        ? generation['known']
        : null;
    if (known is Map<String, dynamic>) {
      _maxTokensController.text = known['maxTokens']?.toString() ?? '';
      _temperatureController.text = known['temperature']?.toString() ?? '';
      _topPController.text = known['topP']?.toString() ?? '';
      _contextWidthController.text = known['contextWidth']?.toString() ?? '';
    } else {
      _maxTokensController.clear();
      _temperatureController.clear();
      _topPController.clear();
      _contextWidthController.clear();
    }
    final compaction = generation is Map<String, dynamic>
        ? generation['compaction']
        : null;
    if (compaction is Map<String, dynamic>) {
      _compactionStrategyController.text =
          compaction['strategy']?.toString() ?? '';
    } else {
      _compactionStrategyController.clear();
    }
  }

  Map<String, dynamic> _ensureMap(Map<String, dynamic> parent, String key) {
    final existing = parent[key];
    if (existing is Map<String, dynamic>) return existing;
    final created = <String, dynamic>{};
    parent[key] = created;
    return created;
  }

  Map<String, dynamic> _ensureAiriExtensions(Map<String, dynamic> doc) {
    final target = _identityTarget(doc);
    final extensions = _ensureMap(target, 'extensions');
    return _ensureMap(extensions, 'airi');
  }

  Future<void> _saveDetail() async {
    final current = _detail;
    if (current == null) return;
    final id = current['id'];
    if (id is! String || id.isEmpty) return;
    final Map<String, dynamic>? document = _decodeDocument(
      _documentController.text,
    );
    if (document == null) return;
    final typedName = _nameController.text.trim();
    final name = typedName;
    if (name.isEmpty) {
      setState(() => _error = 'A name is required.');
      return;
    }
    // Validate generation number fields.
    final maxTokensText = _maxTokensController.text.trim();
    final temperatureText = _temperatureController.text.trim();
    final topPText = _topPController.text.trim();
    final contextWidthText = _contextWidthController.text.trim();
    num? maxTokens;
    num? temperature;
    num? topP;
    num? contextWidth;
    if (maxTokensText.isNotEmpty) {
      maxTokens = num.tryParse(maxTokensText);
      if (maxTokens == null) {
        setState(() => _error = 'maxTokens must be a number.');
        return;
      }
    }
    if (temperatureText.isNotEmpty) {
      temperature = num.tryParse(temperatureText);
      if (temperature == null) {
        setState(() => _error = 'temperature must be a number.');
        return;
      }
    }
    if (topPText.isNotEmpty) {
      topP = num.tryParse(topPText);
      if (topP == null) {
        setState(() => _error = 'topP must be a number.');
        return;
      }
    }
    if (contextWidthText.isNotEmpty) {
      contextWidth = num.tryParse(contextWidthText);
      if (contextWidth == null) {
        setState(() => _error = 'contextWidth must be a number.');
        return;
      }
    }
    final compactionStrategy = _compactionStrategyController.text.trim();
    if (compactionStrategy.isNotEmpty &&
        !const <String>{
          'none',
          'prune',
          'winnow',
          'distill',
        }.contains(compactionStrategy)) {
      setState(() => _error = 'compactionStrategy is invalid.');
      return;
    }

    // Apply typed identity fields into the document.
    document['name'] = name;
    final description = _descriptionController.text.trim();
    if (description.isNotEmpty) {
      _identityTarget(document)['description'] = description;
    }
    final systemPrompt = _systemPromptController.text.trim();
    if (systemPrompt.isNotEmpty) {
      final t = _identityTarget(document);
      if (t.containsKey('system_prompt')) {
        t['system_prompt'] = systemPrompt;
      } else {
        t['systemPrompt'] = systemPrompt;
      }
    }
    final personality = _personalityController.text.trim();
    if (personality.isNotEmpty) {
      _identityTarget(document)['personality'] = personality;
    }
    final scenario = _scenarioController.text.trim();
    if (scenario.isNotEmpty) {
      _identityTarget(document)['scenario'] = scenario;
    }
    final greetings = _greetingsController.text.trim();
    if (greetings.isNotEmpty) {
      final t = _identityTarget(document);
      if (t.containsKey('greetings') && t['greetings'] is List) {
        final list = List<Object?>.from(t['greetings'] as List);
        if (list.isEmpty) {
          list.add(greetings);
        } else {
          list[0] = greetings;
        }
        t['greetings'] = list;
      }
      if (t.containsKey('first_mes') ||
          t.containsKey('firstMes') ||
          !t.containsKey('greetings')) {
        t['first_mes'] = greetings;
      }
    }

    // Apply typed generation fields.
    final existingAiri = _airiExtensions(document);
    final hasGenerationInput =
        maxTokensText.isNotEmpty ||
        temperatureText.isNotEmpty ||
        topPText.isNotEmpty ||
        contextWidthText.isNotEmpty ||
        compactionStrategy.isNotEmpty;
    Map<String, dynamic>? airi;
    if (existingAiri != null || hasGenerationInput) {
      airi = existingAiri ?? _ensureAiriExtensions(document);
    }
    if (airi != null) {
      final generation = _ensureMap(airi, 'generation');
      final known = _ensureMap(generation, 'known');
      if (maxTokensText.isNotEmpty) {
        known['maxTokens'] = maxTokens;
      } else if (known.containsKey('maxTokens')) {
        known.remove('maxTokens');
      }
      if (temperatureText.isNotEmpty) {
        known['temperature'] = temperature;
      } else if (known.containsKey('temperature')) {
        known.remove('temperature');
      }
      if (topPText.isNotEmpty) {
        known['topP'] = topP;
      } else if (known.containsKey('topP')) {
        known.remove('topP');
      }
      if (contextWidthText.isNotEmpty) {
        known['contextWidth'] = contextWidth;
      } else if (known.containsKey('contextWidth')) {
        known.remove('contextWidth');
      }
      if (compactionStrategy.isNotEmpty) {
        final compaction = _ensureMap(generation, 'compaction');
        compaction['strategy'] = compactionStrategy;
      } else if (generation.containsKey('compaction')) {
        generation.remove('compaction');
      }
    }

    _documentController.text = jsonEncode(document);
    _setBusy(true);
    setState(() {
      _error = null;
      _status = null;
    });
    try {
      final result = await widget.client.cardsUpdate(
        id: id,
        name: name,
        document: document,
      );
      if (!mounted) return;
      setState(() => _status = 'Saved "${result.name}" (${result.id})');
      await _load();
      await _open(id, clearStatus: false);
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _delete(String id, String name) async {
    final confirmed = await showDialog<bool>(
      context: context,
      builder: (BuildContext context) => AlertDialog(
        title: const Text('Delete card?'),
        content: Text('Delete "$name" ($id)? This cannot be undone.'),
        actions: <Widget>[
          TextButton(
            onPressed: () => Navigator.of(context).pop(false),
            child: const Text('Cancel'),
          ),
          FilledButton(
            onPressed: () => Navigator.of(context).pop(true),
            child: const Text('Delete'),
          ),
        ],
      ),
    );
    if (confirmed != true) return;

    _setBusy(true);
    setState(() {
      _error = null;
      _status = null;
    });
    try {
      final deleted = await widget.client.cardsDelete(id);
      if (!mounted) return;
      setState(() {
        _status = deleted ? 'Deleted "$name"' : '"$name" was already gone';
        if (deleted) {
          _detail = null;
          _metadata = null;
          _metadataBusy = false;
          _outfits = const <Map<String, dynamic>>[];
          _activeOutfitId = null;
        }
      });
      await _load();
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<String?> _saveExport(String fileName, String jsonPayload) async {
    final saved = await FilePicker.saveFile(
      fileName: fileName,
      bytes: Uint8List.fromList(utf8.encode(jsonPayload)),
      mimeType: 'application/json',
      dialogTitle: 'Export card (JSON)',
    );
    return saved?.toString();
  }

  Future<void> _export(String id) async {
    _setBusy(true);
    setState(() {
      _error = null;
      _status = null;
    });
    try {
      final exported = await widget.client.cardsExport(id);
      if (!mounted) return;
      final saved = await (widget.exportSaver ?? _saveExport)(
        '$id.json',
        exported,
      );
      if (!mounted || saved == null) return;
      setState(() => _status = 'Exported card ($id) to $saved');
    } on DaemonClientException catch (e) {
      if (mounted) setState(() => _error = e.message);
    } on Object catch (e) {
      if (mounted) {
        setState(() => _error = 'Could not save the exported card: $e');
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  /// cannot disagree about which card they act on.
  Widget _cardRow(Map<String, dynamic> card) {
    final id = (card['id'] as String?) ?? '';
    final name = (card['name'] as String?) ?? id;
    return ListTile(
      title: Text(name),
      subtitle: Text(id),
      onTap: () => _open(id),
      trailing: IconButton(
        icon: const Icon(Icons.delete),
        tooltip: 'Delete card',
        onPressed: _busy ? null : () => _delete(id, name),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    final detail = _detail;
    return Scaffold(
      // The refresh spinner is an inline body state, never a route: a pushed
      // modal route would hide the list from the widget tree (and from tests)
      // for the whole request.
      appBar: AppBar(
        title: const Text('Cards'),
        actions: <Widget>[
          IconButton(
            onPressed: _busy ? null : _load,
            icon: const Icon(Icons.refresh),
          ),
        ],
      ),
      body: _busy
          ? const Center(child: CircularProgressIndicator())
          : ListView(
              padding: const EdgeInsets.all(16),
              children: <Widget>[
                if (_error != null)
                  Text(
                    _error!,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                if (_status != null) Text(_status!),
                Card(
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        const Text(
                          'Import a card',
                          style: TextStyle(fontWeight: FontWeight.bold),
                        ),
                        const SizedBox(height: 8),
                        TextField(
                          controller: _importController,
                          decoration: const InputDecoration(
                            labelText: 'Card JSON (object or envelope)',
                          ),
                          maxLines: 3,
                        ),
                        const SizedBox(height: 8),
                        Row(
                          mainAxisAlignment: MainAxisAlignment.end,
                          children: <Widget>[
                            OutlinedButton.icon(
                              onPressed: _busy ? null : _importFile,
                              icon: const Icon(Icons.upload_file),
                              label: const Text('Import file'),
                            ),
                            const SizedBox(width: 8),
                            FilledButton(
                              onPressed: _busy ? null : _import,
                              child: const Text('Import'),
                            ),
                          ],
                        ),
                      ],
                    ),
                  ),
                ),
                const SizedBox(height: 8),
                Card(
                  child: Padding(
                    padding: const EdgeInsets.all(12),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: <Widget>[
                        const Text(
                          'New card',
                          style: TextStyle(fontWeight: FontWeight.bold),
                        ),
                        const SizedBox(height: 8),
                        TextField(
                          controller: _nameController,
                          decoration: const InputDecoration(labelText: 'Name'),
                        ),
                        TextField(
                          controller: _documentController,
                          decoration: const InputDecoration(
                            labelText: 'Card JSON document',
                          ),
                          maxLines: 3,
                        ),
                        const SizedBox(height: 8),
                        Align(
                          alignment: Alignment.centerRight,
                          child: FilledButton(
                            onPressed: _busy ? null : _create,
                            child: const Text('Create'),
                          ),
                        ),
                      ],
                    ),
                  ),
                ),
                const ListTile(title: Text('Cards'), dense: true),
                if (_cardsTruncated)
                  TextButton(
                    key: const Key('cards-load-more'),
                    onPressed: _busy || _loadingMore ? null : _loadMore,
                    child: Text(
                      _loadingMore ? 'Loading more…' : 'Load more cards',
                    ),
                  ),
                if (_cards.isEmpty)
                  const ListTile(title: Text('No cards available'), dense: true)
                else
                  for (final c in _cards) _cardRow(c),
                if (detail != null)
                  Card(
                    key: ValueKey<String>('card-detail-${detail['id'] ?? ''}'),
                    child: Padding(
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.start,
                        children: <Widget>[
                          Text(jsonEncode(detail)),
                          TextField(
                            controller: _nameController,
                            decoration: const InputDecoration(
                              labelText: 'Name',
                            ),
                          ),
                          TextField(
                            controller: _descriptionController,
                            decoration: const InputDecoration(
                              labelText: 'description',
                            ),
                          ),
                          TextField(
                            controller: _systemPromptController,
                            decoration: const InputDecoration(
                              labelText: 'systemPrompt',
                            ),
                            maxLines: 3,
                          ),
                          TextField(
                            controller: _personalityController,
                            decoration: const InputDecoration(
                              labelText: 'personality',
                            ),
                          ),
                          TextField(
                            controller: _scenarioController,
                            decoration: const InputDecoration(
                              labelText: 'scenario',
                            ),
                          ),
                          TextField(
                            controller: _greetingsController,
                            decoration: const InputDecoration(
                              labelText: 'greetings',
                            ),
                          ),
                          TextField(
                            controller: _maxTokensController,
                            decoration: const InputDecoration(
                              labelText: 'maxTokens',
                            ),
                            keyboardType: TextInputType.number,
                          ),
                          TextField(
                            controller: _temperatureController,
                            decoration: const InputDecoration(
                              labelText: 'temperature',
                            ),
                            keyboardType: TextInputType.number,
                          ),
                          TextField(
                            controller: _topPController,
                            decoration: const InputDecoration(
                              labelText: 'topP',
                            ),
                            keyboardType: TextInputType.number,
                          ),
                          TextField(
                            controller: _contextWidthController,
                            decoration: const InputDecoration(
                              labelText: 'contextWidth',
                            ),
                            keyboardType: TextInputType.number,
                          ),
                          TextField(
                            controller: _compactionStrategyController,
                            decoration: const InputDecoration(
                              labelText: 'compactionStrategy',
                            ),
                          ),
                          const SizedBox(height: 8),
                          const Text(
                            'Advanced (raw JSON)',
                            style: TextStyle(fontWeight: FontWeight.bold),
                          ),
                          TextField(
                            controller: _documentController,
                            decoration: const InputDecoration(
                              labelText: 'Card JSON document',
                            ),
                            maxLines: 3,
                          ),
                          const SizedBox(height: 8),
                          Row(
                            mainAxisAlignment: MainAxisAlignment.end,
                            children: <Widget>[
                              OutlinedButton(
                                onPressed: _busy
                                    ? null
                                    : () {
                                        final id = _detail?['id'];
                                        if (id is String) _export(id);
                                      },
                                child: const Text('Export'),
                              ),
                              const SizedBox(width: 8),
                              FilledButton(
                                onPressed: _busy ? null : _saveDetail,
                                child: const Text('Save'),
                              ),
                            ],
                          ),
                          if (_metadata != null) ...<Widget>[
                            CheckboxListTile(
                              title: const Text('Liked'),
                              value: _metadata!.liked,
                              enabled: !_metadataBusy,
                              onChanged: (value) => _setMetadata(
                                liked: value ?? false,
                                bookmarked: _metadata!.bookmarked,
                              ),
                            ),
                            CheckboxListTile(
                              title: const Text('Bookmarked'),
                              value: _metadata!.bookmarked,
                              enabled: !_metadataBusy,
                              onChanged: (value) => _setMetadata(
                                liked: _metadata!.liked,
                                bookmarked: value ?? false,
                              ),
                            ),
                          ],
                          const SizedBox(height: 8),
                          const Text(
                            'Outfits',
                            style: TextStyle(fontWeight: FontWeight.bold),
                          ),
                          const SizedBox(height: 4),
                          if (_outfits.isEmpty)
                            const ListTile(
                              title: Text('No outfits available'),
                              dense: true,
                            )
                          else
                            for (final outfit in _outfits)
                              ListTile(
                                key: ValueKey<String>(
                                  'outfit-${outfit['id'] ?? ''}',
                                ),
                                title: Text(
                                  (outfit['name'] as String?) ??
                                      (outfit['id'] as String?) ??
                                      '',
                                ),
                                subtitle: Text(
                                  (outfit['type'] as String?) ?? '',
                                ),
                                trailing: _activeOutfitId == outfit['id']
                                    ? const Icon(Icons.check)
                                    : null,
                                onTap: _busy
                                    ? null
                                    : () => _selectOutfit(
                                        outfit['id'] as String?,
                                      ),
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
