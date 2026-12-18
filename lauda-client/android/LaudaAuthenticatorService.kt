package `in`.twolp.lauda

import android.accounts.AbstractAccountAuthenticator
import android.accounts.Account
import android.accounts.AccountAuthenticatorResponse
import android.accounts.AccountManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.os.IBinder

/**
 * Authenticator da conta Lauda (ticket #225).
 *
 * Antes era uma casca de Bundle() vazio: o tipo de conta aparecia em
 * "Adicionar conta", mas addAccount não devolvia KEY_INTENT e o Android
 * abortava o fluxo em silêncio — a conta nunca nascia e os SyncAdapters
 * (#35/#40) ficavam sem conta. Agora:
 *  - addAccount/updateCredentials/confirmCredentials abrem a
 *    LaudaLoginActivity via KEY_INTENT;
 *  - getAuthToken devolve o token da sessão gravado (peekAuthToken) ou
 *    força novo login via KEY_INTENT.
 */
class LaudaAccountAuthenticator(private val context: Context) :
    AbstractAccountAuthenticator(context) {

    private fun loginIntent(
        response: AccountAuthenticatorResponse?,
        mode: String,
        account: Account? = null
    ): Bundle {
        val intent = Intent(context, LaudaLoginActivity::class.java).apply {
            putExtra(LaudaLoginActivity.EXTRA_LOGIN_MODE, mode)
            putExtra(AccountManager.KEY_ACCOUNT_AUTHENTICATOR_RESPONSE, response)
            if (account != null) {
                putExtra(LaudaLoginActivity.EXTRA_ACCOUNT_NAME, account.name)
                LaudaAccount.serverUrlFor(context, account)?.let {
                    putExtra(LaudaLoginActivity.EXTRA_SERVER_URL, it)
                }
            }
        }
        return Bundle().apply { putParcelable(AccountManager.KEY_INTENT, intent) }
    }

    override fun editProperties(
        response: AccountAuthenticatorResponse?,
        accountType: String?
    ): Bundle = loginIntent(response, LaudaLoginActivity.MODE_REAUTH)

    override fun addAccount(
        response: AccountAuthenticatorResponse?,
        accountType: String?,
        authTokenType: String?,
        requiredFeatures: Array<out String>?,
        options: Bundle?
    ): Bundle = loginIntent(response, LaudaLoginActivity.MODE_ADD)

    override fun confirmCredentials(
        response: AccountAuthenticatorResponse?,
        account: Account?,
        options: Bundle?
    ): Bundle = loginIntent(response, LaudaLoginActivity.MODE_CONFIRM, account)

    override fun getAuthToken(
        response: AccountAuthenticatorResponse?,
        account: Account?,
        authTokenType: String?,
        options: Bundle?
    ): Bundle {
        if (account == null) {
            return loginIntent(response, LaudaLoginActivity.MODE_ADD)
        }
        val am = AccountManager.get(context)
        val token = am.peekAuthToken(account, LaudaAccount.AUTH_TOKEN_TYPE)
        if (!token.isNullOrEmpty()) {
            return Bundle().apply {
                putString(AccountManager.KEY_ACCOUNT_NAME, account.name)
                putString(AccountManager.KEY_ACCOUNT_TYPE, account.type)
                putString(AccountManager.KEY_AUTHTOKEN, token)
            }
        }
        // Sem token válido: força novo login pela activity.
        return loginIntent(response, LaudaLoginActivity.MODE_REAUTH, account)
    }

    override fun getAuthTokenLabel(authTokenType: String?): String = "Sessão Lauda"

    override fun updateCredentials(
        response: AccountAuthenticatorResponse?,
        account: Account?,
        authTokenType: String?,
        options: Bundle?
    ): Bundle = loginIntent(response, LaudaLoginActivity.MODE_REAUTH, account)

    override fun hasFeatures(
        response: AccountAuthenticatorResponse?,
        account: Account?,
        features: Array<out String>?
    ): Bundle {
        val result = Bundle()
        result.putBoolean(AccountManager.KEY_BOOLEAN_RESULT, false)
        return result
    }
}

class LaudaAuthenticatorService : Service() {
    private lateinit var authenticator: LaudaAccountAuthenticator

    override fun onCreate() {
        super.onCreate()
        authenticator = LaudaAccountAuthenticator(this)
    }

    override fun onBind(intent: Intent?): IBinder? = authenticator.iBinder
}
