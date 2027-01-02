package net.nyxser.messenger

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.os.Bundle
import android.view.ViewGroup.MarginLayoutParams
import android.webkit.JavascriptInterface
import android.webkit.WebView
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.updateLayoutParams
import java.util.concurrent.atomic.AtomicReference

class MainActivity : TauriActivity() {
  private val openedLink = AtomicReference<String?>(null)
  private var page: WebView? = null

  override fun onCreate(savedInstanceState: Bundle?) {
    // The page is always dark, so the system's icons have to be light.
    val dark = SystemBarStyle.dark(Color.TRANSPARENT)
    enableEdgeToEdge(dark, dark)
    window.setBackgroundDrawable(ColorDrawable(Color.parseColor("#07090e")))
    // Android hands over the same link again when it restores the app.
    val fromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
    if (savedInstanceState == null && !fromHistory) keepLink(intent)
    super.onCreate(savedInstanceState)
  }

  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    keepLink(intent)
    page?.evaluateJavascript("window.dispatchEvent(new Event('nyxser-link'))", null)
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    page = webView
    webView.addJavascriptInterface(Bridge(), "NyxserAndroid")
    keepClearOfSystemBars(webView)
  }

  /** Ends the page above the navigation buttons, or above the open keyboard. */
  private fun keepClearOfSystemBars(webView: WebView) {
    ViewCompat.setOnApplyWindowInsetsListener(webView) { view, insets ->
      val taken = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.updateLayoutParams<MarginLayoutParams> {
        setMargins(taken.left, taken.top, taken.right, taken.bottom)
      }
      WindowInsetsCompat.CONSUMED
    }
  }

  private fun keepLink(intent: Intent) {
    if (intent.action == Intent.ACTION_VIEW) openedLink.set(intent.dataString)
  }

  /** What the page can call as `window.NyxserAndroid`. */
  inner class Bridge {
    @JavascriptInterface
    fun share(text: String) {
      val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
      runOnUiThread { startActivity(Intent.createChooser(send, null)) }
    }

    /** The page cannot do this itself, because WebView refuses it. */
    @JavascriptInterface
    fun copy(text: String) {
      runOnUiThread {
        getSystemService(ClipboardManager::class.java)
          .setPrimaryClip(ClipData.newPlainText("Nyxser", text))
      }
    }

    /** The link that opened the app. Gives each one only once. */
    @JavascriptInterface
    fun takeLink(): String? = openedLink.getAndSet(null)
  }
}
