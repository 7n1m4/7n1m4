const FENCE = /^\s*(```|~~~)/

function isObject(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value)
}

// End offset of the JSON object starting at `start`, respecting string escapes.
function objectEnd(text, start) {
  let depth = 0
  let inString = false
  let escaped = false
  for (let i = start; i < text.length; i++) {
    const char = text[i]
    if (inString) {
      if (escaped) {
        escaped = false
      }
      else if (char === '\\') {
        escaped = true
      }
      else if (char === '"') {
        inString = false
      }
      continue
    }
    if (char === '"') {
      inString = true
    }
    else if (char === '{') {
      depth++
    }
    else if (char === '}' && --depth === 0) {
      return i + 1
    }
  }
  return -1
}

function candidateObjects(text, isCandidate) {
  const found = []
  for (let pos = 0; pos < text.length; pos++) {
    if (text[pos] !== '{')
      continue
    const end = objectEnd(text, pos)
    if (end === -1)
      continue
    let value
    try {
      value = JSON.parse(text.slice(pos, end))
    }
    catch {
      // This brace does not start a JSON object literal.
      continue
    }
    if (isCandidate(value))
      found.push({ start: pos, end, value })
  }
  return found
}

/**
 * Extract the one JSON object at the end of a text transcript.
 * `isCandidate` filters inline prose examples from real trailing objects;
 * nested objects inside the trailing object are never treated as duplicates.
 */
export function extractTrailingJson(text, { isCandidate = isObject, subject = 'JSON object' } = {}) {
  const body = text.replace(/\s+$/, '')
  if (body.split(/\r?\n/).some(line => FENCE.test(line)))
    throw new Error(`trailing JSON object is fenced; emit the ${subject} outside code fences`)

  try {
    return JSON.parse(body)
  }
  catch {
    // Fall through to the escape-aware trailing-object scan.
  }

  const found = candidateObjects(body, isCandidate)
  const topLevel = found.filter(object => !found.some(other => other !== object && other.start < object.start && other.end > object.end))
  const trailing = topLevel.filter(object => object.end === body.length)
  if (trailing.length === 0)
    throw new Error(`no trailing JSON object at EOF; expected a ${subject}`)
  if (topLevel.length > 1)
    throw new Error(`multiple trailing JSON objects at EOF; expected exactly one ${subject}`)
  return trailing[0].value
}
