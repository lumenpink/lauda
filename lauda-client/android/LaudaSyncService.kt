package `in`.twolp.lauda

import android.accounts.Account
import android.app.Service
import android.content.AbstractThreadedSyncAdapter
import android.content.ContentProviderClient
import android.content.Context
import android.content.Intent
import android.content.SyncResult
import android.os.Bundle
import android.os.IBinder
import android.util.Log

class LaudaSyncAdapter(context: Context, autoInitialize: Boolean) :
    AbstractThreadedSyncAdapter(context, autoInitialize) {

    override fun onPerformSync(
        account: Account?,
        extras: Bundle?,
        authority: String?,
        provider: ContentProviderClient?,
        syncResult: SyncResult?
    ) {
        val result = syncResult ?: SyncResult()
        if (account == null) {
            Log.e("LaudaSyncAdapter", "onPerformSync sem conta; nada a reconciliar")
            result.stats.numSkippedEntries++
            return
        }
        // A reconciliação real vive no motor (ticket #238): ContactsContract
        // <-> POST /contacts/sync, erros pelos contadores do SyncResult.
        LaudaContactsSync.reconcile(context, account, result)
    }
}

class LaudaSyncService : Service() {
    companion object {
        private var syncAdapter: LaudaSyncAdapter? = null
        private val lock = Any()
    }

    override fun onCreate() {
        super.onCreate()
        synchronized(lock) {
            if (syncAdapter == null) {
                syncAdapter = LaudaSyncAdapter(applicationContext, true)
            }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = syncAdapter?.syncAdapterBinder
}
