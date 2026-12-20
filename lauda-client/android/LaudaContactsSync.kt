package `in`.twolp.lauda

import android.accounts.Account
import android.accounts.AccountManager
import android.content.ContentProviderOperation
import android.content.ContentResolver
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.SyncResult
import android.net.Uri
import android.provider.ContactsContract
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.UUID

/**
 * Suporte HTTP/sessão compartilhado pelos motores de sync (ticket #238).
 *
 * Sem dependências novas: HttpURLConnection + org.json do framework, no
 * mesmo padrão da LaudaLoginActivity (#225). Nenhum segredo em log.
 */
internal object LaudaSyncSupport {
    private const val TAG = "LaudaSyncSupport"

    fun serverUrl(context: Context, account: Account): String? =
        LaudaAccount.serverUrlFor(context, account)?.trimEnd('/')

    /** Token da sessão guardado pelo authenticator (#225), via AccountManager. */
    fun authToken(context: Context, account: Account): String? {
        return try {
            AccountManager.get(context)
                .blockingGetAuthToken(account, LaudaAccount.AUTH_TOKEN_TYPE, false)
        } catch (e: Exception) {
            Log.w(TAG, "blockingGetAuthToken falhou: ${e.message}")
            null
        }
    }

    fun invalidateToken(context: Context, token: String) {
        try {
            @Suppress("DEPRECATION")
            AccountManager.get(context).invalidateAuthToken(LaudaAccount.ACCOUNT_TYPE, token)
        } catch (e: Exception) {
            Log.w(TAG, "invalidateAuthToken falhou: ${e.message}")
        }
    }

    class HttpResult(val code: Int, val body: String)

    /** Requisição HTTP autenticada com o JWT da conta. Lança IOException em falha de rede. */
    @Throws(IOException::class)
    fun request(
        serverUrl: String,
        method: String,
        path: String,
        token: String,
        body: String?,
        contentType: String
    ): HttpResult {
        var connection: HttpURLConnection? = null
        try {
            connection = (URL("$serverUrl$path").openConnection() as HttpURLConnection).apply {
                requestMethod = method
                connectTimeout = 15_000
                readTimeout = 30_000
                setRequestProperty("Authorization", "Bearer $token")
                if (body != null) {
                    doOutput = true
                    setRequestProperty("Content-Type", contentType)
                }
            }
            if (body != null) {
                connection.outputStream.use { it.write(body.toByteArray(Charsets.UTF_8)) }
            }
            val code = connection.responseCode
            val stream = if (code in 200..299 || code == 207) {
                connection.inputStream
            } else {
                connection.errorStream
            }
            val text = stream?.bufferedReader()?.use { it.readText() } ?: ""
            return HttpResult(code, text)
        } finally {
            connection?.disconnect()
        }
    }
}

/**
 * Motor de reconciliação de contatos do ticket #238.
 *
 * Reconcilia os raw contacts da conta Lauda no ContactsContract com o store
 * do servidor via POST /contacts/sync estendido (spec, decisão D1): sobe
 * criações/edições/exclusões locais e desce o que o servidor tem, com o
 * token de sync persistido no userData da conta. Erros nunca são engolidos:
 * saem pelos contadores do SyncResult.
 */
object LaudaContactsSync {
    private const val TAG = "LaudaContactsSync"
    const val KEY_SYNC_TOKEN = "contacts_sync_token"
    private const val KEY_SYNCED_VERSIONS = "contacts_synced_versions"

    private const val MIME_NAME = "vnd.android.cursor.item/name"
    private const val MIME_EMAIL = "vnd.android.cursor.item/email_v2"
    private const val MIME_PHONE = "vnd.android.cursor.item/phone_v2"
    private const val MIME_EVENT = "vnd.android.cursor.item/contact_event"
    private const val MIME_NOTE = "vnd.android.cursor.item/note"

    fun reconcile(context: Context, account: Account, syncResult: SyncResult) {
        val serverUrl = LaudaSyncSupport.serverUrl(context, account)
        if (serverUrl == null) {
            Log.e(TAG, "Conta sem server_url; sincronização de contatos impossível")
            syncResult.stats.numIoExceptions++
            return
        }
        val token = LaudaSyncSupport.authToken(context, account)
        if (token == null) {
            Log.e(TAG, "Sem token de sessão para sincronizar contatos")
            syncResult.stats.numAuthExceptions++
            return
        }

        val am = AccountManager.get(context)
        val resolver = context.contentResolver
        val syncedVersions = loadSyncedVersions(am, account)

        // ---- 1. Coleta local -------------------------------------------------
        val upserts = JSONArray()
        val deletedIds = JSONArray()
        val pendingPhysicalDeletes = mutableListOf<Long>()
        val pushedRawIds = mutableListOf<Long>()

        val rawUri = syncAdapterUri(ContactsContract.RawContacts.CONTENT_URI)
        val projection = arrayOf(
            ContactsContract.RawContacts._ID,
            ContactsContract.RawContacts.SOURCE_ID,
            ContactsContract.RawContacts.DIRTY,
            ContactsContract.RawContacts.DELETED,
            ContactsContract.RawContacts.VERSION
        )
        val selection =
            "${ContactsContract.RawContacts.ACCOUNT_TYPE} = ? AND ${ContactsContract.RawContacts.ACCOUNT_NAME} = ?"
        resolver.query(rawUri, projection, selection, arrayOf(account.type, account.name), null)
            ?.use { cursor ->
                while (cursor.moveToNext()) {
                    val rawId = cursor.getLong(0)
                    var sourceId = cursor.getString(1)
                    val dirty = cursor.getInt(2) == 1
                    val deleted = cursor.getInt(3) == 1
                    val version = cursor.getLong(4)

                    if (deleted) {
                        if (!sourceId.isNullOrEmpty()) {
                            deletedIds.put(sourceId)
                        }
                        pendingPhysicalDeletes.add(rawId)
                        continue
                    }
                    if (sourceId.isNullOrEmpty()) {
                        sourceId = UUID.randomUUID().toString()
                        val values = ContentValues().apply {
                            put(ContactsContract.RawContacts.SOURCE_ID, sourceId)
                        }
                        resolver.update(
                            ContentUris.withAppendedId(rawUri, rawId), values, null, null
                        )
                    }
                    val knownVersion = syncedVersions.optLong(sourceId, -1L)
                    if (dirty || knownVersion != version) {
                        upserts.put(buildEntry(context, account, rawId, sourceId, version))
                        pushedRawIds.add(rawId)
                    }
                }
            }

        // ---- 2. Chamada ao servidor ------------------------------------------
        val payload = JSONObject()
        val savedToken = am.getUserData(account, KEY_SYNC_TOKEN)
        if (!savedToken.isNullOrEmpty()) {
            payload.put("sync_token", savedToken)
        }
        if (upserts.length() > 0) {
            payload.put("upserts", upserts)
        }
        if (deletedIds.length() > 0) {
            payload.put("deleted_ids", deletedIds)
        }

        val response: JSONObject = try {
            val result = LaudaSyncSupport.request(
                serverUrl, "POST", "/contacts/sync", token,
                payload.toString(), "application/json"
            )
            when {
                result.code == HttpURLConnection.HTTP_OK -> JSONObject(result.body)
                result.code == HttpURLConnection.HTTP_UNAUTHORIZED -> {
                    LaudaSyncSupport.invalidateToken(context, token)
                    syncResult.stats.numAuthExceptions++
                    Log.e(TAG, "Servidor recusou a sessão (401) no sync de contatos")
                    return
                }
                else -> {
                    syncResult.stats.numIoExceptions++
                    Log.e(TAG, "Sync de contatos respondeu HTTP ${result.code}")
                    return
                }
            }
        } catch (e: IOException) {
            syncResult.stats.numIoExceptions++
            Log.e(TAG, "Falha de rede no sync de contatos: ${e.message}")
            return
        } catch (e: Exception) {
            syncResult.stats.numParseExceptions++
            Log.e(TAG, "Resposta ilegível no sync de contatos: ${e.message}")
            return
        }

        // ---- 3. Aplica a descida ----------------------------------------------
        val updated = response.optJSONArray("updated") ?: JSONArray()
        for (i in 0 until updated.length()) {
            val entry = updated.optJSONObject(i) ?: continue
            applyServerEntry(context, account, entry, syncResult)
        }
        val serverDeleted = response.optJSONArray("deleted_ids") ?: JSONArray()
        for (i in 0 until serverDeleted.length()) {
            val id = serverDeleted.optString(i)
            if (id.isNotEmpty()) {
                deleteRawBySourceId(resolver, account, id)
                syncResult.stats.numDeletes++
            }
        }

        // ---- 4. Fecha o ciclo ---------------------------------------------------
        for (rawId in pendingPhysicalDeletes) {
            resolver.delete(ContentUris.withAppendedId(rawUri, rawId), null, null)
        }
        for (rawId in pushedRawIds) {
            val values = ContentValues().apply {
                put(ContactsContract.RawContacts.DIRTY, 0)
            }
            resolver.update(ContentUris.withAppendedId(rawUri, rawId), values, null, null)
        }

        val newToken = response.optString("sync_token", "")
        if (newToken.isNotEmpty()) {
            am.setUserData(account, KEY_SYNC_TOKEN, newToken)
        }
        saveSyncedVersions(context, am, account)

        Log.i(
            TAG,
            "Sync de contatos concluído: ${upserts.length()} subiram, " +
                "${updated.length()} desceram, ${deletedIds.length()} exclusões locais, " +
                "${serverDeleted.length()} exclusões do servidor"
        )
    }

    private fun syncAdapterUri(base: Uri): Uri =
        base.buildUpon().appendQueryParameter("caller_is_syncadapter", "true").build()

    private fun loadSyncedVersions(am: AccountManager, account: Account): JSONObject {
        val raw = am.getUserData(account, KEY_SYNCED_VERSIONS)
        if (raw.isNullOrEmpty()) {
            return JSONObject()
        }
        return try {
            JSONObject(raw)
        } catch (e: Exception) {
            JSONObject()
        }
    }

    /** Reconstrói o mapa id → VERSION das linhas limpas, pra próxima rodada. */
    private fun saveSyncedVersions(context: Context, am: AccountManager, account: Account) {
        val map = JSONObject()
        val rawUri = syncAdapterUri(ContactsContract.RawContacts.CONTENT_URI)
        val projection = arrayOf(
            ContactsContract.RawContacts.SOURCE_ID,
            ContactsContract.RawContacts.DIRTY,
            ContactsContract.RawContacts.DELETED,
            ContactsContract.RawContacts.VERSION
        )
        val selection =
            "${ContactsContract.RawContacts.ACCOUNT_TYPE} = ? AND ${ContactsContract.RawContacts.ACCOUNT_NAME} = ?"
        context.contentResolver.query(
            rawUri, projection, selection, arrayOf(account.type, account.name), null
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val sourceId = cursor.getString(0) ?: continue
                val dirty = cursor.getInt(1) == 1
                val deleted = cursor.getInt(2) == 1
                if (!dirty && !deleted) {
                    map.put(sourceId, cursor.getLong(3))
                }
            }
        }
        am.setUserData(account, KEY_SYNCED_VERSIONS, map.toString())
    }

    private class LocalContactData(
        var displayName: String? = null,
        val emails: MutableList<String> = mutableListOf(),
        val phones: MutableList<String> = mutableListOf(),
        var birthday: String? = null,
        var notes: String? = null
    )

    private fun readLocalData(resolver: ContentResolver, rawId: Long): LocalContactData {
        val data = LocalContactData()
        val projection = arrayOf(
            ContactsContract.Data.MIMETYPE,
            ContactsContract.Data.DATA1,
            ContactsContract.Data.DATA2
        )
        val selection = "${ContactsContract.Data.RAW_CONTACT_ID} = ?"
        resolver.query(
            ContactsContract.Data.CONTENT_URI, projection, selection,
            arrayOf(rawId.toString()), null
        )?.use { cursor ->
            while (cursor.moveToNext()) {
                val mime = cursor.getString(0) ?: continue
                val value1 = cursor.getString(1)
                val value2 = cursor.getString(2)
                when (mime) {
                    MIME_NAME -> data.displayName = value1
                    MIME_EMAIL -> if (!value1.isNullOrEmpty()) data.emails.add(value1)
                    MIME_PHONE -> if (!value1.isNullOrEmpty()) data.phones.add(value1)
                    MIME_EVENT -> {
                        if (value2 == ContactsContract.CommonDataKinds.Event.TYPE_BIRTHDAY.toString()) {
                            data.birthday = value1
                        }
                    }
                    MIME_NOTE -> data.notes = value1
                }
            }
        }
        return data
    }

    /** Monta a ContactEntry JSON de um raw contact local (spec §4.2). */
    private fun buildEntry(
        context: Context,
        account: Account,
        rawId: Long,
        sourceId: String,
        version: Long
    ): JSONObject {
        val data = readLocalData(context.contentResolver, rawId)
        val nowSec = System.currentTimeMillis() / 1000

        val entry = JSONObject()
        entry.put("id", sourceId)
        entry.put("username", account.name)
        if (data.displayName != null) {
            entry.put("display_name", data.displayName)
        }
        entry.put("primary_email", data.emails.firstOrNull() ?: "")
        if (data.emails.size > 1) {
            entry.put("secondary_emails", JSONArray(data.emails.drop(1)))
        }
        if (data.phones.isNotEmpty()) {
            entry.put("phone_numbers", JSONArray(data.phones))
        }
        if (data.birthday != null) {
            entry.put("birthday", data.birthday)
        }
        if (data.notes != null) {
            entry.put("notes", data.notes)
        }
        entry.put("vcard_raw", synthesizeVCard(sourceId, data))
        entry.put("has_autocrypt", false)
        entry.put("etag", "android-v$version")
        entry.put("version", version)
        entry.put("created_at", nowSec)
        entry.put("updated_at", nowSec)
        return entry
    }

    private fun vCardEscape(value: String): String =
        value.replace("\\", "\\\\")
            .replace(";", "\\;")
            .replace(",", "\\,")
            .replace("\n", "\\n")

    /** vCard 4.0 mínimo: o servidor extrai o aniversário do BDAY do vCard. */
    private fun synthesizeVCard(sourceId: String, data: LocalContactData): String {
        val lines = mutableListOf("BEGIN:VCARD", "VERSION:4.0", "UID:$sourceId")
        if (data.displayName != null) {
            lines.add("FN:${vCardEscape(data.displayName!!)}")
        }
        for (email in data.emails) {
            lines.add("EMAIL:${vCardEscape(email)}")
        }
        for (phone in data.phones) {
            lines.add("TEL:${vCardEscape(phone)}")
        }
        if (data.birthday != null) {
            lines.add("BDAY:${data.birthday}")
        }
        if (data.notes != null) {
            lines.add("NOTE:${vCardEscape(data.notes!!)}")
        }
        lines.add("END:VCARD")
        return lines.joinToString("\r\n")
    }

    /** Insere ou substitui os dados de um raw contact a partir da entrada do servidor. */
    private fun applyServerEntry(
        context: Context,
        account: Account,
        entry: JSONObject,
        syncResult: SyncResult
    ) {
        val resolver = context.contentResolver
        val sourceId = entry.optString("id", "")
        if (sourceId.isEmpty()) {
            return
        }
        val dataUri = syncAdapterUri(ContactsContract.Data.CONTENT_URI)
        val ops = arrayListOf<ContentProviderOperation>()

        val existingRawId = findRawIdBySourceId(resolver, account, sourceId)
        val rawIdForData: Long
        if (existingRawId != null) {
            ops.add(
                ContentProviderOperation.newDelete(dataUri)
                    .withSelection(
                        "${ContactsContract.Data.RAW_CONTACT_ID} = ?",
                        arrayOf(existingRawId.toString())
                    )
                    .build()
            )
            rawIdForData = existingRawId
            syncResult.stats.numUpdates++
        } else {
            val rawUri = syncAdapterUri(ContactsContract.RawContacts.CONTENT_URI)
            ops.add(
                ContentProviderOperation.newInsert(rawUri)
                    .withValue(ContactsContract.RawContacts.ACCOUNT_TYPE, account.type)
                    .withValue(ContactsContract.RawContacts.ACCOUNT_NAME, account.name)
                    .withValue(ContactsContract.RawContacts.SOURCE_ID, sourceId)
                    .build()
            )
            rawIdForData = -1L
            syncResult.stats.numInserts++
        }

        fun dataOp(mime: String, value1: String?, value2: String?) {
            val builder = ContentProviderOperation.newInsert(dataUri)
                .withValue(ContactsContract.Data.MIMETYPE, mime)
                .withValue(ContactsContract.Data.DATA1, value1)
                .withValue(ContactsContract.Data.DATA2, value2)
            if (rawIdForData >= 0) {
                builder.withValue(ContactsContract.Data.RAW_CONTACT_ID, rawIdForData)
            } else {
                builder.withValueBackReference(ContactsContract.Data.RAW_CONTACT_ID, 0)
            }
            ops.add(builder.build())
        }

        val displayName = entry.optString("display_name", "")
        if (displayName.isNotEmpty()) {
            dataOp(MIME_NAME, displayName, null)
        }
        val primaryEmail = entry.optString("primary_email", "")
        if (primaryEmail.isNotEmpty()) {
            dataOp(MIME_EMAIL, primaryEmail, "1")
        }
        val secondary = entry.optJSONArray("secondary_emails") ?: JSONArray()
        for (i in 0 until secondary.length()) {
            val email = secondary.optString(i)
            if (email.isNotEmpty()) {
                dataOp(MIME_EMAIL, email, "2")
            }
        }
        val phones = entry.optJSONArray("phone_numbers") ?: JSONArray()
        for (i in 0 until phones.length()) {
            val phone = phones.optString(i)
            if (phone.isNotEmpty()) {
                dataOp(MIME_PHONE, phone, "2")
            }
        }
        val birthday = entry.optString("birthday", "")
        if (birthday.isNotEmpty()) {
            dataOp(MIME_EVENT, birthday, "3")
        }
        val notes = entry.optString("notes", "")
        if (notes.isNotEmpty()) {
            dataOp(MIME_NOTE, notes, null)
        }

        try {
            resolver.applyBatch(ContactsContract.AUTHORITY, ops)
        } catch (e: Exception) {
            syncResult.stats.numIoExceptions++
            Log.e(TAG, "Falha ao aplicar contato $sourceId do servidor: ${e.message}")
        }
    }

    private fun findRawIdBySourceId(
        resolver: ContentResolver,
        account: Account,
        sourceId: String
    ): Long? {
        val rawUri = syncAdapterUri(ContactsContract.RawContacts.CONTENT_URI)
        val selection =
            "${ContactsContract.RawContacts.ACCOUNT_TYPE} = ? AND " +
                "${ContactsContract.RawContacts.ACCOUNT_NAME} = ? AND " +
                "${ContactsContract.RawContacts.SOURCE_ID} = ?"
        resolver.query(
            rawUri,
            arrayOf(ContactsContract.RawContacts._ID),
            selection,
            arrayOf(account.type, account.name, sourceId),
            null
        )?.use { cursor ->
            if (cursor.moveToFirst()) {
                return cursor.getLong(0)
            }
        }
        return null
    }

    private fun deleteRawBySourceId(resolver: ContentResolver, account: Account, sourceId: String) {
        val rawId = findRawIdBySourceId(resolver, account, sourceId) ?: return
        val rawUri = syncAdapterUri(ContactsContract.RawContacts.CONTENT_URI)
        resolver.delete(ContentUris.withAppendedId(rawUri, rawId), null, null)
    }
}
