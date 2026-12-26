// SPDX-License-Identifier: MIT

import 'package:intl/intl.dart';

final DateFormat _wireDateFormat = DateFormat('MMM d, yyyy HH:mm');

/// Read a wire timestamp (ms epoch) defensively: anything other than a
/// positive number is treated as absent rather than failing the build.
DateTime? parseWireTimestamp(Object? value) {
  if (value is! num) return null;
  // toInt() throws on NaN/Infinity, which can arrive from a malformed wire
  // reply; reject those before converting.
  if (value is double && !value.isFinite) return null;
  final milliseconds = value.toInt();
  if (milliseconds <= 0) return null;
  // Out-of-range epoch: Dart DateTime's inclusive limit is ±8640000000000000 ms.
  if (milliseconds > 8640000000000000) return null;
  return DateTime.fromMillisecondsSinceEpoch(milliseconds);
}

String formatWireTimestamp(DateTime timestamp) =>
    _wireDateFormat.format(timestamp);
