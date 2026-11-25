// The interop rig's only screen (ADR 0010). While it's open, the control
// channel listens on the device's 127.0.0.1, and the host reaches it with
// `adb forward`. It keeps the screen on, so Android doesn't stop the nodes
// while a test runs.

package kouneli.rig

import android.app.Activity
import android.os.Bundle
import android.view.WindowManager
import android.widget.TextView

class RigActivity : Activity() {
    private var server: ControlServer? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContentView(TextView(this).apply { text = "Kouneli rig on 127.0.0.1:$CONTROL_PORT" })
        server = ControlServer(applicationContext).also { it.start() }
    }

    override fun onDestroy() {
        server?.close()
        server = null
        super.onDestroy()
    }
}
