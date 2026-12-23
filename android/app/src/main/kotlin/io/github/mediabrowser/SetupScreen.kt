package io.github.mediabrowser

import android.app.Activity
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.TextView

/** Fits on one line of a phone. */
private const val MAX_NAME = 32

/** Asks where the library is: offers what the home network announces, and a field to type its address. */
class SetupScreen(private val activity: Activity, private val chosen: (String) -> Unit) {
    private val view: View = activity.findViewById(R.id.setup)
    private val foundTitle: TextView = activity.findViewById(R.id.found_title)
    private val foundList: ViewGroup = activity.findViewById(R.id.found)
    private val field: EditText = activity.findViewById(R.id.address)
    private val invalid: View = activity.findViewById(R.id.invalid)
    private val keyboard = activity.getSystemService(InputMethodManager::class.java)
    private val discovery = Discovery(activity, ::list)

    /** Once the user types, a library that turns up doesn't take the selection away. */
    private var typing = false

    val isShown get() = view.visibility == View.VISIBLE

    init {
        field.setOnClickListener {
            typing = true
            keyboard.showSoftInput(field, 0)
        }
        field.setOnEditorActionListener { _, _, _ ->
            connect()
            true
        }
        activity.findViewById<View>(R.id.connect).setOnClickListener { connect() }
    }

    fun show(current: String?) {
        typing = false
        invalid.visibility = View.GONE
        field.setText(current ?: networkPrefix(activity).orEmpty())
        field.setSelection(field.length())
        list(emptyMap())
        view.visibility = View.VISIBLE
        field.requestFocus()
        search()
    }

    fun hide() {
        pause()
        keyboard.hideSoftInputFromWindow(field.windowToken, 0)
        view.visibility = View.GONE
    }

    /** Searches the network while the screen is in front. */
    fun search() {
        if (isShown) discovery.start()
    }

    fun pause() = discovery.stop()

    private fun connect() {
        val address = homeAddress(field.text.toString())
        invalid.visibility = if (address == null) View.VISIBLE else View.GONE
        if (address != null) chosen(address)
    }

    /** Keeps a name from the network short and on its line, so that it can't pass for the address below it. */
    private fun oneLine(name: String): String {
        val plain = name.replace(Regex("""[\p{C}\p{Z}]+"""), " ").trim()
        return if (plain.length <= MAX_NAME) plain else plain.take(MAX_NAME - 1).trimEnd() + "…"
    }

    private fun list(libraries: Map<String, String>) {
        val selected = foundList.focusedChild?.tag
        val hadNone = foundList.childCount == 0
        foundTitle.setText(if (libraries.isEmpty()) R.string.setup_searching else R.string.setup_found)
        foundList.removeAllViews()
        for ((name, address) in libraries) {
            val button = LayoutInflater.from(activity).inflate(R.layout.found, foundList, false) as Button
            button.text = activity.getString(R.string.setup_library, oneLine(name), address)
            button.tag = address
            button.setOnClickListener { chosen(address) }
            foundList.addView(button)
        }
        val select = foundList.findViewWithTag<View>(selected) ?: foundList.getChildAt(0)
        if (select != null && (selected != null || (hadNone && !typing))) select.requestFocus()
    }
}
