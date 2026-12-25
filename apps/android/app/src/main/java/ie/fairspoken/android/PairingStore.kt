package ie.fairspoken.android

import android.content.Context

/** The server that the phone is connected to, kept in the app's private storage and left out of backups. */
class PairingStore(context: Context) {
    private val saved = context.getSharedPreferences("bark", Context.MODE_PRIVATE)

    var pairing: Pairing?
        get() = saved.getString("url", null)?.let {
            Pairing(it, saved.getString("token", null), saved.getString("name", null).orEmpty())
        }
        set(value) = saved.edit()
            .putString("url", value?.url)
            .putString("token", value?.token)
            .putString("name", value?.name)
            .apply()

    /** Where the button was left: the side of the screen, and how far down it as a part of the height. */
    var buttonOnLeft: Boolean
        get() = saved.getBoolean("buttonOnLeft", false)
        set(value) = saved.edit().putBoolean("buttonOnLeft", value).apply()

    var buttonHeight: Float
        get() = saved.getFloat("buttonHeight", 0.4f)
        set(value) = saved.edit().putFloat("buttonHeight", value).apply()
}
