package dev.mirror.app.service

import android.Manifest.permission.WRITE_SECURE_SETTINGS
import android.app.Activity
import android.app.ActivityManager
import android.app.AppOpsManager
import android.app.ApplicationExitInfo
import android.app.KeyguardManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Process
import android.os.SystemClock
import android.provider.Settings
import android.provider.Settings.Secure
import android.security.advancedprotection.AdvancedProtectionManager
import dev.mirror.app.control.ControlBench
import dev.mirror.app.control.InputService
import dev.mirror.app.core.Closures
import dev.mirror.app.core.CoreCommand
import dev.mirror.app.core.CoreEvent
import dev.mirror.app.core.Notes
import dev.mirror.app.core.Stored
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowActivityManager.ApplicationExitInfoBuilder
import org.robolectric.shadows.ShadowBuild
import org.robolectric.shadows.ShadowProcess
import org.robolectric.shadows.ShadowSystemClock
import org.robolectric.util.ReflectionHelpers

/** Lo que cambia en cada marca y lo que hace el celular por su cuenta, con lo que cuenta un Android simulado. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = ServiceApp::class, sdk = [31], qualifiers = "es-w393dp-h895dp-440dpi", shadows = [FakeDisplayInfo::class])
class MarcasEnVivo : ControlBench() {
    @get:Rule val folder = TemporaryFolder()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val notes by lazy { Stored(folder.newFile("notas.json"), Notes.serializer(), Notes(), scope, Dispatchers.Unconfined) }
    private val closures by lazy { Closures(notes, scope, System::currentTimeMillis) }
    private val ops get() = shadowOf(app.getSystemService(AppOpsManager::class.java))

    /** La app mira la marca una sola vez: aquí cada prueba es otro celular. */
    private fun brand(manufacturer: String, brand: String = manufacturer) {
        ShadowBuild.setManufacturer(manufacturer)
        ShadowBuild.setBrand(brand)
        Brand::class.java.getDeclaredField("mine").apply { isAccessible = true }.set(null, null)
    }

    @After
    fun forget() {
        brand("robolectric")
        scope.cancel()
    }

    private fun op(number: Int, mode: Int) = ops.setMode(number, Process.myUid(), app.packageName, mode)

    // --- Abrir ventanas en un Xiaomi ---

    @Test
    fun a_un_xiaomi_se_le_miran_sus_dos_permisos() {
        brand("Xiaomi", "Redmi")
        for ((background, locked, expected) in listOf(Triple(0, 0, true), Triple(1, 0, false), Triple(0, 1, false), Triple(5, 0, false))) {
            op(10021, background)
            op(10020, locked)
            assertEquals("$background y $locked", expected, Permissions.refresh(app).windows)
        }
        op(10021, 1)
        brand("motorola")
        assertTrue("en los demás no existe ese permiso", Permissions.refresh(app).windows)
    }

    /** Hay celulares que con la pantalla bloqueada no dan la captura, y se aprende para pedirla antes. A un Xiaomi le pasa por otra cosa. */
    @Test
    fun lo_que_impide_un_xiaomi_no_se_aprende_como_cosa_de_la_pantalla_bloqueada() {
        shadowOf(app.getSystemService(KeyguardManager::class.java)).setKeyguardLocked(true)
        ops.setMode("android:project_media", Process.myUid(), app.packageName, AppOpsManager.MODE_ALLOWED)
        op(10021, 1)
        fun learns(manufacturer: String): Boolean {
            brand(manufacturer)
            startService()
            enableAccessibility()
            arrive(CoreEvent.Connected("pc", home), CoreEvent.StartView("pc", view))
            answerProjection(granted = false)
            return app.getSharedPreferences("captura", Context.MODE_PRIVATE).contains("anticipar")
        }
        assertFalse(learns("Xiaomi"))
        service.destroy()
        assertTrue(learns("motorola"))
    }

    /** Una pantalla que este celular sí tiene. [scheme]: la clase de dirección que espera, si espera alguna. */
    private fun declare(component: String, action: String?, scheme: String? = null) {
        val screen = component.split('/').let { (pkg, name) -> ComponentName(pkg, name) }
        val packages = shadowOf(app.packageManager)
        packages.addActivityIfNotPresent(screen)
        val filter = IntentFilter(action ?: return).apply { addCategory(Intent.CATEGORY_DEFAULT) }
        scheme?.let(filter::addDataScheme)
        packages.addIntentFilterForActivity(screen, filter)
    }

    /** Las pantallas del fabricante cambian con cada versión: si no está ninguna, queda la que existe siempre. */
    @Test
    fun se_abre_la_primera_pantalla_que_exista() {
        shadowOf(app).checkActivities(true)
        declare("com.android.settings/.Info", Settings.ACTION_APPLICATION_DETAILS_SETTINGS, scheme = "package")
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        fun opens(permission: Permission): Intent {
            Permissions.fix(activity, permission)
            pass(50)
            return shadowOf(activity).nextStartedActivity
        }
        brand("Xiaomi", "POCO")
        assertEquals(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, opens(Permission.STAY).action)
        declare("com.miui.securitycenter/com.miui.permcenter.autostart.AutoStartManagementActivity", null)
        assertEquals("com.miui.securitycenter", opens(Permission.STAY).component!!.packageName)
        declare("com.miui.securitycenter/.Lista", "miui.intent.action.OP_AUTO_START")
        assertEquals("miui.intent.action.OP_AUTO_START", opens(Permission.STAY).action)
        declare("com.miui.securitycenter/.Editor", "miui.intent.action.APP_PERM_EDITOR")
        val editor = opens(Permission.WINDOWS)
        assertEquals("com.miui.securitycenter" to app.packageName, editor.`package` to editor.getStringExtra("extra_pkgname"))
        brand("samsung")
        declare("com.samsung.android.lool/.Lista", "com.samsung.android.sm.ACTION_OPEN_CHECKABLE_LISTACTIVITY")
        assertEquals("la de no suspender, y no las otras", 2, opens(Permission.STAY).getIntExtra("activity_type", 0))
        brand("OPPO")
        val info = opens(Permission.STAY)
        assertEquals("package:${app.packageName}", info.dataString)
    }

    @Test
    fun activar_la_depuracion_lleva_a_donde_toca() {
        val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
        fun opens(): String? {
            Permissions.openDebugging(activity)
            return shadowOf(activity).nextStartedActivity.action
        }
        assertEquals("primero hay que tocar siete veces", Settings.ACTION_DEVICE_INFO_SETTINGS, opens())
        Settings.Global.putInt(app.contentResolver, Settings.Global.DEVELOPMENT_SETTINGS_ENABLED, 1)
        assertEquals(Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS, opens())
    }

    // --- La Protección avanzada ---

    /** No hay aquí un Android 17 que simular: es el 16, que ya la trae, diciendo que es el siguiente. */
    @Test @Config(sdk = [36])
    fun la_proteccion_avanzada_solo_impide_manejarlo_desde_android_17() {
        val manager = app.getSystemService(AdvancedProtectionManager::class.java)
        manager.javaClass.methods.first { it.name == "setAdvancedProtectionEnabled" }.invoke(manager, true)
        assertFalse("en la 16 no toca la accesibilidad", Permissions.refresh(app).shielded)
        fun version(sdk: Int) = ReflectionHelpers.setStaticField(Build.VERSION::class.java, "SDK_INT", sdk)
        version(37)
        try {
            assertTrue(Permissions.refresh(app).shielded)
            shadowOf(app).grantPermissions(WRITE_SECURE_SETTINGS)
            startService()
            skip(4)
            assertEquals("activarla no serviría: Android la apagaría otra vez", null, Secure.getString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES))
        } finally {
            version(36)
        }
    }

    // --- El nombre ---

    @Test
    fun se_llama_como_lo_llama_su_duenio() {
        assertEquals("sin nombre, el modelo", Build.MODEL, phoneName(app))
        startService()
        fun told(name: String?): String {
            Settings.Global.putString(app.contentResolver, Settings.Global.DEVICE_NAME, name)
            service.get().onStatusChanged()
            pass(50)
            return core.last<CoreCommand.SetState>()!!.state.name
        }
        assertEquals("el cambio llega solo al PC", "Galaxy de Ana", told(" Galaxy de Ana "))
        assertEquals(Build.MODEL, told("  "))
        parts.updateSettings { it.copy(deviceName = "El mío") }
        assertEquals("el que se le puso en Slipcast manda", "El mío", told("Galaxy de Ana"))
    }

    // --- Los cierres ---

    private val hour = 60 * 60_000L

    /** Lo que Android recuerda: murió hace [ago], y la app acaba de volver. */
    private fun died(ago: Long, reason: Int, why: String? = null, process: String = app.packageName) =
        shadowOf(app.getSystemService(ActivityManager::class.java)).addApplicationExitInfo(
            ApplicationExitInfoBuilder.newBuilder().setProcessName(process).setPackageUid(Process.myUid()).setRealUid(Process.myUid()).setPid(99)
                .setReason(reason).setDescription(why).setTimestamp(System.currentTimeMillis() - ago).build(),
        )

    private fun awake(hours: Long) {
        ShadowSystemClock.advanceBy(Duration.ofHours(hours))
        ShadowProcess.setStartElapsedRealtime(SystemClock.elapsedRealtime())
    }

    @Test
    fun se_cuenta_lo_que_el_celular_cerro_y_no_lo_que_fallo_ella() {
        awake(hours = 40)
        fun counted(ago: Long, reason: Int, why: String? = null, process: String = app.packageName): Int {
            closures.attended()
            died(ago, reason, why, process)
            closures.appStarted(app)
            return notes.value.closures.size
        }
        assertEquals(0, counted(20 * hour, ApplicationExitInfo.REASON_CRASH))
        assertEquals("la cerraron", 1, counted(10 * hour, ApplicationExitInfo.REASON_USER_REQUESTED, "stop com.x due to from pid 1"))
        assertEquals("solo cuenta la última vez", 0, counted(9 * hour, ApplicationExitInfo.REASON_PACKAGE_UPDATED))
        assertEquals("sin memoria, y tardó en volver", 1, counted(8 * hour, ApplicationExitInfo.REASON_LOW_MEMORY))
        assertEquals("su propio límite", 0, counted(7 * hour, ApplicationExitInfo.REASON_OTHER, "MemoryLimiter:AnonSwap"))
        assertEquals(1, counted(6 * hour, ApplicationExitInfo.REASON_OTHER, "kill background"))
        assertEquals("volvió enseguida", 0, counted(60_000, ApplicationExitInfo.REASON_USER_REQUESTED))
    }

    @Test
    fun otro_proceso_y_los_cierres_de_antes_de_apagarlo_no_cuentan() {
        awake(hours = 2)
        died(3 * hour, ApplicationExitInfo.REASON_USER_REQUESTED)
        died(hour, ApplicationExitInfo.REASON_USER_REQUESTED, process = "${app.packageName}:otro")
        closures.appStarted(app)
        assertEquals(emptyList<Long>(), notes.value.closures)
    }

    private fun boots(count: Int) = Settings.Global.putInt(app.contentResolver, Settings.Global.BOOT_COUNT, count)

    @Test
    fun el_aviso_de_que_arranco_el_celular_queda_apuntado() {
        parts.closures = closures
        boots(7)
        BootReceiver().onReceive(app, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        pass(200)
        assertEquals("actualizarse no es arrancar", 0, notes.value.boot)
        BootReceiver().onReceive(app, Intent(Intent.ACTION_BOOT_COMPLETED))
        until("que se apunte") { notes.value.boot == 7 }
    }

    /** Se abre la app a las dos horas de encender el celular, y nadie la había despertado. */
    @Test
    fun si_no_arranco_con_el_celular_se_sabe_al_abrirla() {
        boots(8)
        shadowOf(app.packageManager).getInternalMutablePackageInfo(app.packageName).lastUpdateTime = 1
        val life = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        fun open(hours: Long) {
            awake(hours)
            life.launch { closures.appOpened(app) }
            skip(200)
        }
        closures.phoneStarted(8)
        open(hours = 2)
        assertFalse("Android sí avisó", closures.due.value)
        closures.phoneStarted(7)
        awake(hours = 0)
        ShadowSystemClock.advanceBy(Duration.ofMinutes(1))
        life.launch { closures.appOpened(app) }
        skip(200)
        assertFalse("ya estaba en marcha", closures.due.value)
        open(hours = 0)
        assertTrue(closures.due.value)
        life.cancel()
    }

    /** Que Android tarde en ponerla en marcha no es que nadie la apagara. */
    @Test
    fun reactivar_la_accesibilidad_cuenta_solo_si_la_habian_apagado() {
        parts.closures = closures
        shadowOf(app).grantPermissions(WRITE_SECURE_SETTINGS)
        val ours = InputService.id(app)
        /** Cuántas veces cuenta arrancar con esa lista y que Android la ponga en marcha. */
        fun repaired(before: String): Int {
            closures.attended()
            Secure.putString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES, before)
            startService()
            skip(4)
            until("que la active") { ours in Secure.getString(app.contentResolver, Secure.ENABLED_ACCESSIBILITY_SERVICES).orEmpty() }
            enableAccessibility()
            passForReal(500)
            return notes.value.closures.size
        }
        assertEquals("seguía en la lista", 0, repaired("com.otra/.Servicio:$ours"))
        InputService.current.value!!.onUnbind(null)
        service.destroy()
        assertEquals("ya no estaba", 1, repaired("com.otra/.Servicio"))
    }
}
