package `in`.twolp.lauda

import android.accounts.AccountAuthenticatorResponse
import android.accounts.AccountManager
import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.text.InputType
import android.util.Log
import android.view.View
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

/**
 * Tela de login nativa do authenticator (ticket #225).
 *
 * É o destino do KEY_INTENT de addAccount/getAuthToken/updateCredentials/
 * confirmCredentials. Coleta servidor, usuário e senha, autentica pela mesma
 * API do app (POST /auth/login) e, em sucesso, cria/atualiza a conta via
 * LaudaAccount e responde ao AccountManager. Sem dependências novas:
 * layout programático, HttpURLConnection e org.json do framework.
 */
class LaudaLoginActivity : Activity() {

    companion object {
        const val EXTRA_LOGIN_MODE = "in.twolp.lauda.extra.LOGIN_MODE"
        const val EXTRA_ACCOUNT_NAME = "in.twolp.lauda.extra.ACCOUNT_NAME"
        const val EXTRA_SERVER_URL = "in.twolp.lauda.extra.SERVER_URL"

        const val MODE_ADD = "add"
        const val MODE_REAUTH = "reauth"
        const val MODE_CONFIRM = "confirm"

        private const val TAG = "LaudaLogin"
        private const val DEFAULT_SERVER_URL = "https://lauda.lohn.in"
    }

    private var authenticatorResponse: AccountAuthenticatorResponse? = null
    private var mode: String = MODE_ADD

    private lateinit var serverInput: EditText
    private lateinit var usernameInput: EditText
    private lateinit var passwordInput: EditText
    private lateinit var errorView: TextView
    private lateinit var submitButton: Button

    @Suppress("DEPRECATION")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        authenticatorResponse =
            intent.getParcelableExtra(AccountManager.KEY_ACCOUNT_AUTHENTICATOR_RESPONSE)
        authenticatorResponse?.onRequestContinued()
        mode = intent.getStringExtra(EXTRA_LOGIN_MODE) ?: MODE_ADD

        val padding = (16 * resources.displayMetrics.density).toInt()
        val layout = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(padding, padding, padding, padding)
        }

        fun label(text: String) = TextView(this).apply { this.text = text }
        fun field(hint: String, type: Int) = EditText(this).apply {
            this.hint = hint
            inputType = type
        }

        layout.addView(label("Servidor"))
        serverInput = field(
            DEFAULT_SERVER_URL,
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
        )
        serverInput.setText(intent.getStringExtra(EXTRA_SERVER_URL) ?: DEFAULT_SERVER_URL)
        layout.addView(serverInput)

        layout.addView(label("Usuário"))
        usernameInput = field(
            "voce@exemplo.org",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
        )
        usernameInput.setText(intent.getStringExtra(EXTRA_ACCOUNT_NAME) ?: "")
        layout.addView(usernameInput)

        layout.addView(label("Senha"))
        passwordInput = field(
            "Senha",
            InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
        )
        layout.addView(passwordInput)

        errorView = TextView(this).apply {
            visibility = View.GONE
            setTextColor(0xFFB00020.toInt())
        }
        layout.addView(errorView)

        submitButton = Button(this).apply {
            text = "Entrar"
            setOnClickListener { submit() }
        }
        layout.addView(submitButton)

        setContentView(layout)
    }

    private fun showError(message: String) {
        errorView.text = message
        errorView.visibility = View.VISIBLE
        submitButton.isEnabled = true
    }

    private fun normalizeServerUrl(raw: String): String {
        var url = raw.trim().trimEnd('/')
        if (!url.startsWith("http://") && !url.startsWith("https://")) {
            url = "https://$url"
        }
        return url
    }

    private fun submit() {
        val serverUrl = normalizeServerUrl(serverInput.text.toString())
        val username = usernameInput.text.toString().trim()
        val password = passwordInput.text.toString()
        if (username.isEmpty() || password.isEmpty()) {
            showError("Preencha usuário e senha.")
            return
        }
        errorView.visibility = View.GONE
        submitButton.isEnabled = false

        thread(name = "lauda-login") {
            val outcome = authenticate(serverUrl, username, password)
            runOnUiThread {
                when (outcome) {
                    is AuthOutcome.Success -> finishWithSuccess(serverUrl, password, outcome)
                    is AuthOutcome.Failure -> showError(outcome.message)
                }
            }
        }
    }

    private sealed class AuthOutcome {
        data class Success(val username: String, val sessionToken: String) : AuthOutcome()
        data class Failure(val message: String) : AuthOutcome()
    }

    /** Autentica em POST {servidor}/auth/login — a mesma API do app Dioxus. */
    private fun authenticate(serverUrl: String, username: String, password: String): AuthOutcome {
        var connection: HttpURLConnection? = null
        return try {
            val payload = JSONObject()
                .put("username", username)
                .put("password", password)
                .toString()
            connection = (URL("$serverUrl/auth/login").openConnection() as HttpURLConnection).apply {
                requestMethod = "POST"
                connectTimeout = 15_000
                readTimeout = 30_000
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
            }
            connection.outputStream.use { it.write(payload.toByteArray(Charsets.UTF_8)) }

            when (connection.responseCode) {
                HttpURLConnection.HTTP_OK -> {
                    val body = connection.inputStream.bufferedReader().use { it.readText() }
                    val json = JSONObject(body)
                    val sessionToken = json.getString("token")
                    val accountUsername = json.optString("username", username)
                    AuthOutcome.Success(accountUsername, sessionToken)
                }
                HttpURLConnection.HTTP_UNAUTHORIZED ->
                    AuthOutcome.Failure("Usuário ou senha inválidos.")
                else ->
                    AuthOutcome.Failure("Servidor respondeu ${connection.responseCode}. Confira o endereço do servidor.")
            }
        } catch (e: Exception) {
            Log.w(TAG, "Falha de rede no login: ${e.message}")
            AuthOutcome.Failure("Não foi possível falar com o servidor: ${e.message}")
        } finally {
            connection?.disconnect()
        }
    }

    private fun finishWithSuccess(serverUrl: String, password: String, success: AuthOutcome.Success) {
        val account = LaudaAccount.createOrUpdateAccount(
            this,
            success.username,
            serverUrl,
            password,
            success.sessionToken
        )

        val result = Bundle().apply {
            putString(AccountManager.KEY_ACCOUNT_NAME, account.name)
            putString(AccountManager.KEY_ACCOUNT_TYPE, account.type)
            if (mode == MODE_CONFIRM) {
                putBoolean(AccountManager.KEY_BOOLEAN_RESULT, true)
            }
        }
        authenticatorResponse?.onResult(result)
        authenticatorResponse = null
        setResult(RESULT_OK, Intent().putExtras(result))
        finish()
    }

    override fun onBackPressed() {
        authenticatorResponse?.onError(AccountManager.ERROR_CODE_CANCELED, "cancelado")
        authenticatorResponse = null
        setResult(RESULT_CANCELED)
        @Suppress("DEPRECATION")
        super.onBackPressed()
    }
}
