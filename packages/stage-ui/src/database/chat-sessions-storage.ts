import type { ChatSessionRecord, ChatSessionsIndex } from '../types/chat-session'

import { stripLargeInlineImagesForPersistence } from '../stores/chat/message-sanitizer'
import { storage } from './storage'

/**
 * Storage-direct chat-session persistence (`local:chat/index/<userId>` +
 * `local:chat/sessions/<id>`), inlined from the retired
 * `chat-sessions.repo.ts`. Semantics are identical to the repo they
 * replace: reads catch to null, writes throw, session writes strip
 * oversized inline images and JSON-clone before `setItemRaw`, and every
 * call goes through the `storage.*` properties at call time (so test
 * spies on `storage.setItemRaw` keep working) — `setItemRaw`/
 * `removeItem` still enqueue BYOS sync.
 */
export async function getStoredChatIndex(userId: string) {
  const key = `local:chat/index/${userId}`
  try {
    return await storage.getItemRaw<ChatSessionsIndex>(key)
  }
  catch (err) {
    console.error(`[ChatSessionsRepo] Failed to get index for ${userId}:`, err)
    return null
  }
}

export async function saveStoredChatIndex(index: ChatSessionsIndex) {
  const key = `local:chat/index/${index.userId}`
  try {
    const cleanIndex = JSON.parse(JSON.stringify(index))
    await storage.setItemRaw(key, cleanIndex)
  }
  catch (err) {
    console.error(`[ChatSessionsRepo] Failed to save index for ${index.userId}:`, err)
    throw err
  }
}

export async function getStoredChatSession(sessionId: string) {
  const key = `local:chat/sessions/${sessionId}`
  try {
    return await storage.getItemRaw<ChatSessionRecord>(key)
  }
  catch (err) {
    console.error(`[ChatSessionsRepo] Failed to get session ${sessionId}:`, err)
    return null
  }
}

export async function saveStoredChatSession(sessionId: string, record: ChatSessionRecord) {
  const key = `local:chat/sessions/${sessionId}`
  try {
    // NOTICE: Strip oversized inline `data:` images before the IndexedDB write —
    // session history otherwise accumulates multi-megabyte base64 strings that
    // bloat the heap, outbox sync, and storage quota (see message-sanitizer).
    const cleanRecord = JSON.parse(JSON.stringify({
      ...record,
      messages: stripLargeInlineImagesForPersistence(record.messages),
    }))
    await storage.setItemRaw(key, cleanRecord)
  }
  catch (err) {
    console.error(`[ChatSessionsRepo] Failed to save session ${sessionId}:`, err)
    throw err
  }
}

export async function deleteStoredChatSession(sessionId: string) {
  try {
    await storage.removeItem(`local:chat/sessions/${sessionId}`)
  }
  catch (err) {
    console.error(`[ChatSessionsRepo] Failed to delete session ${sessionId}:`, err)
    throw err
  }
}
