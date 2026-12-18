package `in`.twolp.lauda

import android.accounts.Account
import android.accounts.AccountManager
import android.content.ContentResolver
import android.content.Context
import android.os.Bundle
import android.util.Log
import org.json.JSONObject
import java.io.File

/**
 * Peça única de criação/atualização da conta Lauda no AccountManager (ticket #225).
 *
 * Usada pela LaudaLoginActivity (fluxo "Adicionar conta" e re-login), pelo
 * authenticator e pela MainActivity (espelho da sessão do app). Ao criar a
 * conta, habilita a sincronização das authorities de contatos e calendário
 * para que as chaves apareçam na tela da conta e os SyncAdapters (#35/#40)
 * tenham conta para sincronizar.
 *
 * Nenhum segredo (senha ou token) é registrado em log.
 */
object LaudaAccount {
    const val ACCOUNT_TYPE = "in.twolp.lauda"
    const val AUTH_TOKEN_TYPE = "lauda.session"
    const val KEY_SERVER_URL = "server_url"

    const val AUTHORITY_CONTACTS = "com.android.contacts"
    const val AUTHORITY_CALENDAR = "com.android.calendar"

    private const val TAG = "LaudaAccount"

    fun accountFor(username: String): Account = Account(username, ACCOUNT_TYPE)

    fun findAccount(context: Context, username: String): Account? {
        val am = AccountManager.get(context)
        return am.getAccountsByType(ACCOUNT_TYPE).firstOrNull { it.name == username }
    }

    /**
     * Cria a conta se não existir e atualiza credenciais/dados se existir.
     * [password] e [sessionToken] são opcionais: o espelho da sessão do app
     * só tem o token; o login nativo tem os dois.
     */
    fun createOrUpdateAccount(
        context: Context,
        username: String,
        serverUrl: String,
        password: String?,
        sessionToken: String?
    ): Account {
        val am = AccountManager.get(context)
        val account = accountFor(username)
        val userData = Bundle().apply { putString(KEY_SERVER_URL, serverUrl) }

        if (findAccount(context, username) == null) {
            am.addAccountExplicitly(account, password, userData)
            Log.i(TAG, "Conta Lauda criada para $username")
        } else {
            am.setUserData(account, KEY_SERVER_URL, serverUrl)
            if (password != null) {
                am.setPassword(account, password)
            }
            Log.i(TAG, "Conta Lauda atualizada para $username")
        }
        if (sessionToken != null) {
            am.setAuthToken(account, AUTH_TOKEN_TYPE, sessionToken)
        }
        enableSync(account)
        return account
    }

    /** Habilita as chaves de sincronização de contatos e calendário da conta. */
    fun enableSync(account: Account) {
        for (authority in listOf(AUTHORITY_CONTACTS, AUTHORITY_CALENDAR)) {
            ContentResolver.setIsSyncable(account, authority, 1)
            ContentResolver.setSyncAutomatically(account, authority, true)
        }
    }

    fun serverUrlFor(context: Context, account: Account): String? {
        val am = AccountManager.get(context)
        return am.getUserData(account, KEY_SERVER_URL)
    }

    /**
     * Espelha a sessão gravada pelo app (session.json) na conta do Android:
     * é o que faz o login interno do app criar/atualizar a conta, sem passo
     * manual (item 2 do #225). Só o token é usado como credencial; sem
     * arquivo ou sem token, não faz nada.
     */
    fun syncAccountFromSessionFile(context: Context) {
        val sessionFile = listOf(
            File(context.filesDir, "session.json"),
            File("/data/data/in.twolp.lauda/files/session.json"),
            File("/data/data/in.twolp.lauda/session.json")
        ).firstOrNull { it.isFile } ?: return

        try {
            val json = JSONObject(sessionFile.readText())
            val sessionToken = json.optString("token", "").ifEmpty { return }
            val username = json.optString("username", "").ifEmpty { return }
            val serverUrl = json.optString("server_url", "").ifEmpty { return }
            createOrUpdateAccount(context, username, serverUrl, null, sessionToken)
        } catch (e: Exception) {
            Log.w(TAG, "session.json ilegível; espelho da conta ignorado: ${e.message}")
        }
    }
}
