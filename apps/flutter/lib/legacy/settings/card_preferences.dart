// SPDX-License-Identifier: MIT

import '../../daemon_client/daemon_client.dart';

/// Keep the selected id even when the card was removed from the library.
Future<({String? id, Map<String, dynamic>? card})> loadCardPreferences(
  DaemonClient client,
) async {
  final settings = await client.settingsGet('cards');
  final rawId = settings['activeCardId'] ?? settings['active_card_id'];
  final id = rawId is String && rawId.isNotEmpty ? rawId : null;
  final card = id == null ? null : await client.cardsGet(id);
  return (id: id, card: card);
}

Map<String, dynamic> cardFields(Object? value) =>
    value is Map<String, dynamic> ? value : const <String, dynamic>{};

/// Replace only the edited branch of the latest document. The editor owns
/// read-back and decides how to report a refresh failure after this commit.
Future<Map<String, dynamic>> saveCardPreferences(
  DaemonClient client,
  String id,
  Map<String, dynamic> loaded,
  void Function(Map<String, dynamic> airi) edit,
) async {
  final base = await client.cardsGet(id) ?? loaded;
  final extensions = cardFields(base['extensions']);
  final airi = <String, dynamic>{...cardFields(extensions['airi'])};
  edit(airi);
  final updated = <String, dynamic>{
    ...base,
    'extensions': <String, dynamic>{...extensions, 'airi': airi},
  };
  await client.cardsUpdate(id: id, name: null, document: updated);
  return updated;
}
