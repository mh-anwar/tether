// SPDX-License-Identifier: GPL-3.0-or-later
package app.tether.screen

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

class ConsentManifestTest {
    @Test
    fun activitiesWaitingForAndroidResultsStayAlive() {
        val android = "http://schemas.android.com/apk/res/android"
        val manifest = DocumentBuilderFactory.newInstance().apply {
            isNamespaceAware = true
        }.newDocumentBuilder().parse(File("src/main/AndroidManifest.xml"))
        val activities = manifest.getElementsByTagName("activity")
        val waiting = mutableSetOf(".ConsentActivity", ".CodesActivity")
        for (index in 0 until activities.length) {
            val activity = activities.item(index) as Element
            val name = activity.getAttributeNS(android, "name")
            if (waiting.remove(name)) {
                assertFalse("$name must receive onActivityResult", activity.getAttributeNS(android, "noHistory").toBoolean())
            }
        }
        assertTrue("Missing activities: $waiting", waiting.isEmpty())
    }
}
