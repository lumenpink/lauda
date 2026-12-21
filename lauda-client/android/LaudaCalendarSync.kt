package `in`.twolp.lauda

import android.accounts.Account
import android.accounts.AccountManager
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.SyncResult
import android.net.Uri
import android.provider.CalendarContract
import android.util.Log
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URLEncoder
import java.text.SimpleDateFormat
import java.util.Locale
import java.util.TimeZone
import java.util.UUID

/**
 * Motor de reconciliação de calendário do ticket #238.
 *
 * Não existe endpoint JSON de sync de calendário no servidor, então a rota
 * é o CalDAV embarcado (spec, decisão D2): desce via REPORT sync-collection
 * (RFC 6578) e sobe via PUT/DELETE por item em
 * /dav/calendars/{username}/default/{uid}.ics, com o Bearer JWT da conta.
 * Os eventos vivem no CalendarContract sob a conta Lauda. Erros nunca são
 * engolidos: saem pelos contadores do SyncResult.
 */
object LaudaCalendarSync {
    private const val TAG = "LaudaCalendarSync"
    const val KEY_SYNC_TOKEN = "calendar_sync_token"

    private const val CALENDAR_NAME = "lauda-default"
    private const val CALENDAR_DISPLAY_NAME = "Agenda Lauda"

    fun reconcile(context: Context, account: Account, syncResult: SyncResult) {
        val serverUrl = LaudaSyncSupport.serverUrl(context, account)
        if (serverUrl == null) {
            Log.e(TAG, "Conta sem server_url; sincronização de calendário impossível")
            syncResult.stats.numIoExceptions++
            return
        }
        val token = LaudaSyncSupport.authToken(context, account)
        if (token == null) {
            Log.e(TAG, "Sem token de sessão para sincronizar calendário")
            syncResult.stats.numAuthExceptions++
            return
        }

        val resolver = context.contentResolver
        val calendarId = ensureCalendar(resolver, account)
        if (calendarId < 0) {
            syncResult.stats.numIoExceptions++
            Log.e(TAG, "Não foi possível garantir o calendário local do Lauda")
            return
        }

        val usernamePath = URLEncoder.encode(account.name, "UTF-8").replace("+", "%20")

        // ---- 1. Subida primeiro (a descida é idempotente por _SYNC_ID) --------
        if (!pushLocalChanges(context, resolver, account, calendarId, serverUrl, token, syncResult)) {
            return // 401 já invalidou o token e contou o erro; próxima rodada re-login
        }

        // ---- 2. Descida via REPORT sync-collection -----------------------------
        val am = AccountManager.get(context)
        val savedToken = am.getUserData(account, KEY_SYNC_TOKEN) ?: ""
        val reportBody = """<?xml version="1.0" encoding="utf-8" ?>
<D:sync-collection xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav"><D:sync-token>$savedToken</D:sync-token><D:sync-level>1</D:sync-level><D:prop><D:getetag/><C:calendar-data/></D:prop></D:sync-collection>"""

        // O corpo é o REPORT sync-collection, mas o verbo vai como POST:
        // HttpURLConnection no Android recusa métodos fora da lista padrão
        // (ProtocolException pra REPORT/PROPFIND) e o servidor do Lauda
        // despacha o REPORT pelo conteúdo do corpo, não pelo verbo.
        val result = try {
            LaudaSyncSupport.request(
                serverUrl, "POST", "/dav/calendars/$usernamePath/default/",
                token, reportBody, "application/xml; charset=utf-8"
            )
        } catch (e: IOException) {
            syncResult.stats.numIoExceptions++
            Log.e(TAG, "Falha de rede no REPORT de calendário: ${e.message}")
            return
        }
        when {
            result.code == HttpURLConnection.HTTP_UNAUTHORIZED -> {
                LaudaSyncSupport.invalidateToken(context, token)
                syncResult.stats.numAuthExceptions++
                Log.e(TAG, "Servidor recusou a sessão (401) no REPORT de calendário")
                return
            }
            result.code != 207 -> {
                syncResult.stats.numIoExceptions++
                Log.e(TAG, "REPORT de calendário respondeu HTTP ${result.code}")
                return
            }
        }

        applyMultistatus(resolver, calendarId, result.body, syncResult)

        val newToken = extractSyncToken(result.body)
        if (newToken != null) {
            am.setUserData(account, KEY_SYNC_TOKEN, newToken)
        }
        Log.i(TAG, "Sync de calendário concluído")
    }

    private fun syncAdapterUri(base: Uri, account: Account? = null): Uri {
        val builder = base.buildUpon()
            .appendQueryParameter("caller_is_syncadapter", "true")
        if (account != null) {
            builder.appendQueryParameter(CalendarContract.Calendars.ACCOUNT_TYPE, account.type)
                .appendQueryParameter(CalendarContract.Calendars.ACCOUNT_NAME, account.name)
        }
        return builder.build()
    }

    /** Garante o calendário local da conta (nome canônico do servidor: "Agenda Lauda"). */
    private fun ensureCalendar(resolver: ContentResolver, account: Account): Long {
        val projection = arrayOf(CalendarContract.Calendars._ID)
        val selection =
            "${CalendarContract.Calendars.ACCOUNT_TYPE} = ? AND " +
                "${CalendarContract.Calendars.ACCOUNT_NAME} = ? AND " +
                "${CalendarContract.Calendars.NAME} = ?"
        resolver.query(
            CalendarContract.Calendars.CONTENT_URI, projection, selection,
            arrayOf(account.type, account.name, CALENDAR_NAME), null
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                return cursor.getLong(0)
            }
        }

        val values = ContentValues().apply {
            put(CalendarContract.Calendars.NAME, CALENDAR_NAME)
            put(CalendarContract.Calendars.ACCOUNT_TYPE, account.type)
            put(CalendarContract.Calendars.ACCOUNT_NAME, account.name)
            put(CalendarContract.Calendars.CALENDAR_DISPLAY_NAME, CALENDAR_DISPLAY_NAME)
            put(CalendarContract.Calendars.CALENDAR_COLOR, 0xFF3366CC.toInt())
            put(CalendarContract.Calendars.CALENDAR_ACCESS_LEVEL, CalendarContract.CalendarAccessLevels.ACCESS_OWNER)
            put(CalendarContract.Calendars.OWNER_ACCOUNT, account.name)
            put(CalendarContract.Calendars.SYNC_EVENTS, 1)
            put(CalendarContract.Calendars.VISIBLE, 1)
            put(CalendarContract.Calendars.CALENDAR_TIME_ZONE, "UTC")
        }
        val uri = resolver.insert(syncAdapterUri(CalendarContract.Calendars.CONTENT_URI, account), values)
        return if (uri != null) ContentUris.parseId(uri) else -1L
    }

    private class LocalEvent(
        val rowId: Long,
        var syncId: String?,
        val deleted: Boolean,
        val title: String?,
        val description: String?,
        val location: String?,
        val dtstart: Long,
        val dtend: Long,
        val allDay: Boolean,
        val rrule: String?,
        val status: Int
    )

    /** Sobe criações/edições/exclusões locais. Devolve false só em 401 (sessão morta). */
    private fun pushLocalChanges(
        context: Context,
        resolver: ContentResolver,
        account: Account,
        calendarId: Long,
        serverUrl: String,
        token: String,
        syncResult: SyncResult
    ): Boolean {
        val eventsUri = syncAdapterUri(CalendarContract.Events.CONTENT_URI)
        val projection = arrayOf(
            CalendarContract.Events._ID,
            CalendarContract.Events._SYNC_ID,
            CalendarContract.Events.DIRTY,
            CalendarContract.Events.DELETED,
            CalendarContract.Events.TITLE,
            CalendarContract.Events.DESCRIPTION,
            CalendarContract.Events.EVENT_LOCATION,
            CalendarContract.Events.DTSTART,
            CalendarContract.Events.DTEND,
            CalendarContract.Events.ALL_DAY,
            CalendarContract.Events.RRULE,
            CalendarContract.Events.STATUS
        )
        val pending = mutableListOf<LocalEvent>()
        resolver.query(
            eventsUri, projection,
            "${CalendarContract.Events.CALENDAR_ID} = ?",
            arrayOf(calendarId.toString()), null
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val dirty = cursor.getInt(2) == 1
                val deleted = cursor.getInt(3) == 1
                val syncId = cursor.getString(1)
                if (!dirty && !deleted && !syncId.isNullOrEmpty()) {
                    continue
                }
                pending.add(
                    LocalEvent(
                        rowId = cursor.getLong(0),
                        syncId = syncId,
                        deleted = deleted,
                        title = cursor.getString(4),
                        description = cursor.getString(5),
                        location = cursor.getString(6),
                        dtstart = cursor.getLong(7),
                        dtend = cursor.getLong(8),
                        allDay = cursor.getInt(9) == 1,
                        rrule = cursor.getString(10),
                        status = if (cursor.isNull(11)) 1 else cursor.getInt(11)
                    )
                )
            }
        }

        for (event in pending) {
            if (event.syncId.isNullOrEmpty()) {
                event.syncId = UUID.randomUUID().toString()
                val values = ContentValues().apply {
                    put(CalendarContract.Events._SYNC_ID, event.syncId)
                }
                resolver.update(
                    ContentUris.withAppendedId(eventsUri, event.rowId), values, null, null
                )
            }
            val itemPath = "/dav/calendars/" +
                "${URLEncoder.encode(account.name, "UTF-8").replace("+", "%20")}" +
                "/default/${event.syncId}.ics"
            try {
                if (event.deleted) {
                    val result = LaudaSyncSupport.request(
                        serverUrl, "DELETE", itemPath, token, null, "text/calendar"
                    )
                    if (result.code == HttpURLConnection.HTTP_UNAUTHORIZED) {
                        LaudaSyncSupport.invalidateToken(context, token)
                        syncResult.stats.numAuthExceptions++
                        return false
                    }
                    if (result.code in 200..299 || result.code == HttpURLConnection.HTTP_NOT_FOUND) {
                        resolver.delete(
                            ContentUris.withAppendedId(eventsUri, event.rowId), null, null
                        )
                        syncResult.stats.numDeletes++
                    } else {
                        syncResult.stats.numIoExceptions++
                        Log.e(TAG, "DELETE de evento respondeu HTTP ${result.code}")
                    }
                } else {
                    val ics = buildIcs(event)
                    val result = LaudaSyncSupport.request(
                        serverUrl, "PUT", itemPath, token, ics, "text/calendar; charset=utf-8"
                    )
                    if (result.code == HttpURLConnection.HTTP_UNAUTHORIZED) {
                        LaudaSyncSupport.invalidateToken(context, token)
                        syncResult.stats.numAuthExceptions++
                        return false
                    }
                    if (result.code in 200..299) {
                        val values = ContentValues().apply {
                            put(CalendarContract.Events.DIRTY, 0)
                        }
                        resolver.update(
                            ContentUris.withAppendedId(eventsUri, event.rowId),
                            values, null, null
                        )
                        syncResult.stats.numUpdates++
                    } else {
                        syncResult.stats.numIoExceptions++
                        Log.e(TAG, "PUT de evento respondeu HTTP ${result.code}")
                    }
                }
            } catch (e: IOException) {
                syncResult.stats.numIoExceptions++
                Log.e(TAG, "Falha de rede subindo evento: ${e.message}")
                return true
            }
        }
        return true
    }

    private fun icalEscape(value: String): String =
        value.replace("\\", "\\\\")
            .replace(";", "\\;")
            .replace(",", "\\,")
            .replace("\r\n", "\\n")
            .replace("\n", "\\n")

    private fun icalUnescape(value: String): String =
        value.replace("\\n", "\n")
            .replace("\\;", ";")
            .replace("\\,", ",")
            .replace("\\\\", "\\")

    private fun utcDateTimeFormat(): SimpleDateFormat =
        SimpleDateFormat("yyyyMMdd'T'HHmmss'Z'", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }

    private fun utcDateFormat(): SimpleDateFormat =
        SimpleDateFormat("yyyyMMdd", Locale.US).apply {
            timeZone = TimeZone.getTimeZone("UTC")
        }

    /** Serializa o evento local no iCalendar que o from_ical do servidor aceita. */
    private fun buildIcs(event: LocalEvent): String {
        val lines = mutableListOf(
            "BEGIN:VCALENDAR",
            "VERSION:2.0",
            "PRODID:-//Lauda//PT-BR",
            "BEGIN:VEVENT",
            "UID:${event.syncId}",
            "DTSTAMP:${utcDateTimeFormat().format(System.currentTimeMillis())}",
            "SUMMARY:${icalEscape(event.title ?: "")}"
        )
        if (!event.description.isNullOrEmpty()) {
            lines.add("DESCRIPTION:${icalEscape(event.description)}")
        }
        if (!event.location.isNullOrEmpty()) {
            lines.add("LOCATION:${icalEscape(event.location)}")
        }
        if (event.allDay) {
            // DTEND de dia inteiro é exclusivo nos dois lados (iCalendar e
            // CalendarContract): a data é a do próprio DTEND em UTC.
            lines.add("DTSTART;VALUE=DATE:${utcDateFormat().format(event.dtstart)}")
            lines.add("DTEND;VALUE=DATE:${utcDateFormat().format(event.dtend)}")
        } else {
            lines.add("DTSTART:${utcDateTimeFormat().format(event.dtstart)}")
            lines.add("DTEND:${utcDateTimeFormat().format(event.dtend)}")
        }
        if (!event.rrule.isNullOrEmpty()) {
            lines.add("RRULE:${event.rrule}")
        }
        lines.add(
            "STATUS:" + when (event.status) {
                0 -> "TENTATIVE"
                2 -> "CANCELLED"
                else -> "CONFIRMED"
            }
        )
        lines.add("END:VEVENT")
        lines.add("END:VCALENDAR")
        return lines.joinToString("\r\n") + "\r\n"
    }

    /** O sync-token da resposta é o último elemento da multistatus. */
    private fun extractSyncToken(xml: String): String? {
        val open = "<D:sync-token>"
        val close = "</D:sync-token>"
        val start = xml.lastIndexOf(open)
        if (start < 0) {
            return null
        }
        val rest = xml.substring(start + open.length)
        val end = rest.indexOf(close)
        if (end < 0) {
            return null
        }
        return rest.substring(0, end).trim().ifEmpty { null }
    }

    private fun extractTag(block: String, open: String, close: String): String? {
        val start = block.indexOf(open)
        if (start < 0) {
            return null
        }
        val rest = block.substring(start + open.length)
        val end = rest.indexOf(close)
        if (end < 0) {
            return null
        }
        return rest.substring(0, end)
    }

    /** Aplica a multistatus do sync-collection: upserts com calendar-data e deletes com 404. */
    private fun applyMultistatus(
        resolver: ContentResolver,
        calendarId: Long,
        xml: String,
        syncResult: SyncResult
    ) {
        val blocks = xml.split("<D:response>").drop(1)
        for (block in blocks) {
            val href = extractTag(block, "<D:href>", "</D:href>")?.trim() ?: continue
            val uid = href.substringAfterLast('/').removeSuffix(".ics")
            if (uid.isEmpty()) {
                continue
            }
            if (block.contains("HTTP/1.1 404")) {
                deleteEventBySyncId(resolver, calendarId, uid)
                syncResult.stats.numDeletes++
                continue
            }
            val ics = extractTag(block, "<![CDATA[", "]]>") ?: continue
            val parsed = parseIcsEvent(ics) ?: continue
            upsertLocalEvent(resolver, calendarId, uid, parsed, syncResult)
        }
    }

    private class ParsedEvent(
        var summary: String = "",
        var description: String? = null,
        var location: String? = null,
        var dtstart: Long = 0,
        var dtend: Long = 0,
        var allDay: Boolean = false,
        var rrule: String? = null,
        var status: Int = 1
    )

    /** Parse mínimo de VEVENT (espelha os campos que CalendarEvent::from_ical lê). */
    private fun parseIcsEvent(ics: String): ParsedEvent? {
        // Desdobramento de linhas (RFC 5545 §3.1)
        val unfolded = mutableListOf<String>()
        for (rawLine in ics.split("\r\n", "\n")) {
            if ((rawLine.startsWith(" ") || rawLine.startsWith("\t")) && unfolded.isNotEmpty()) {
                unfolded[unfolded.lastIndex] = unfolded.last() + rawLine.substring(1)
            } else if (rawLine.isNotEmpty()) {
                unfolded.add(rawLine)
            }
        }

        val event = ParsedEvent()
        var sawUid = false
        for (line in unfolded) {
            val colon = line.indexOf(':')
            if (colon < 0) {
                continue
            }
            val nameWithParams = line.substring(0, colon)
            val name = nameWithParams.substringBefore(';')
            val value = line.substring(colon + 1)
            when (name) {
                "UID" -> sawUid = value.isNotEmpty()
                "SUMMARY" -> event.summary = icalUnescape(value)
                "DESCRIPTION" -> event.description = icalUnescape(value)
                "LOCATION" -> event.location = icalUnescape(value)
                "DTSTART" -> {
                    val parsed = parseIcalTime(value, nameWithParams.contains("VALUE=DATE"))
                    event.dtstart = parsed.first
                    event.allDay = parsed.second
                }
                "DTEND" -> {
                    val parsed = parseIcalTime(value, nameWithParams.contains("VALUE=DATE"))
                    event.dtend = parsed.first
                }
                "RRULE" -> event.rrule = value
                "STATUS" -> event.status = when (value.trim()) {
                    "TENTATIVE" -> 0
                    "CANCELLED" -> 2
                    else -> 1
                }
            }
        }
        if (!sawUid) {
            return null
        }
        if (event.dtend == 0L) {
            event.dtend = event.dtstart
        }
        return event
    }

    /** Devolve (epoch ms, é data pura). Datas puras viram meia-noite UTC do dia. */
    private fun parseIcalTime(value: String, isDate: Boolean): Pair<Long, Boolean> {
        val clean = value.trim()
        return if (isDate || !clean.contains('T')) {
            val datePart = clean.take(8)
            val parsed = SimpleDateFormat("yyyyMMdd", Locale.US).apply {
                timeZone = TimeZone.getTimeZone("UTC")
                isLenient = false
            }.parse(datePart)
            Pair(parsed?.time ?: 0L, true)
        } else {
            // Com ou sem o sufixo Z, o servidor trata o horário como UTC.
            val parsed = SimpleDateFormat("yyyyMMdd'T'HHmmss", Locale.US).apply {
                timeZone = TimeZone.getTimeZone("UTC")
                isLenient = false
            }.parse(clean.removeSuffix("Z"))
            Pair(parsed?.time ?: 0L, false)
        }
    }

    private fun upsertLocalEvent(
        resolver: ContentResolver,
        calendarId: Long,
        uid: String,
        parsed: ParsedEvent,
        syncResult: SyncResult
    ) {
        val eventsUri = syncAdapterUri(CalendarContract.Events.CONTENT_URI)
        val values = ContentValues().apply {
            put(CalendarContract.Events.TITLE, parsed.summary)
            put(CalendarContract.Events.DESCRIPTION, parsed.description)
            put(CalendarContract.Events.EVENT_LOCATION, parsed.location)
            put(CalendarContract.Events.DTSTART, parsed.dtstart)
            put(CalendarContract.Events.DTEND, parsed.dtend)
            put(CalendarContract.Events.ALL_DAY, if (parsed.allDay) 1 else 0)
            put(CalendarContract.Events.RRULE, parsed.rrule)
            put(CalendarContract.Events.EVENT_TIMEZONE, "UTC")
            put(CalendarContract.Events.STATUS, parsed.status)
            put(CalendarContract.Events._SYNC_ID, uid)
            put(CalendarContract.Events.DIRTY, 0)
        }

        var existingId: Long? = null
        resolver.query(
            eventsUri,
            arrayOf(CalendarContract.Events._ID),
            "${CalendarContract.Events.CALENDAR_ID} = ? AND ${CalendarContract.Events._SYNC_ID} = ?",
            arrayOf(calendarId.toString(), uid),
            null
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                existingId = cursor.getLong(0)
            }
        }

        if (existingId != null) {
            resolver.update(
                ContentUris.withAppendedId(eventsUri, existingId!!), values, null, null
            )
            syncResult.stats.numUpdates++
        } else {
            values.put(CalendarContract.Events.CALENDAR_ID, calendarId)
            resolver.insert(eventsUri, values)
            syncResult.stats.numInserts++
        }
    }

    private fun deleteEventBySyncId(resolver: ContentResolver, calendarId: Long, uid: String) {
        val eventsUri = syncAdapterUri(CalendarContract.Events.CONTENT_URI)
        resolver.delete(
            eventsUri,
            "${CalendarContract.Events.CALENDAR_ID} = ? AND ${CalendarContract.Events._SYNC_ID} = ?",
            arrayOf(calendarId.toString(), uid)
        )
    }
}
