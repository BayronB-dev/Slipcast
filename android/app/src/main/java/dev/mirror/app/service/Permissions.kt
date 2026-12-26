package dev.mirror.app.service

import android.Manifest.permission.POST_NOTIFICATIONS
import android.Manifest.permission.RECORD_AUDIO
import android.Manifest.permission.WRITE_SECURE_SETTINGS
import android.annotation.SuppressLint
import android.app.Activity
import android.app.AppOpsManager
import android.app.NotificationManager
import android.content.ActivityNotFoundException
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.os.Process
import android.os.SystemClock
import android.provider.Settings
import android.provider.Settings.Secure
import android.security.advancedprotection.AdvancedProtectionManager
import android.util.Log
import android.view.inputmethod.InputMethodManager
import androidx.annotation.StringRes
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import androidx.core.net.toUri
import dev.mirror.app.R
import dev.mirror.app.control.InputService
import dev.mirror.app.control.ProjectionActivity
import dev.mirror.app.control.RemoteIme
import dev.mirror.app.core.LOG_TAG
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.Serializable
import kotlinx.serialization.Transient

/**
 * Lo que Android debe conceder para que el PC pueda ver y manejar este celular. [detail] en null: lo dice su marca.
 * [optional]: sin él todo lo demás funciona, así que no se cuenta entre los que faltan. [restricted]: desde Android 13
 * puede estar bloqueado para una app que no viene de una tienda, y la persona tiene que desbloquearlo antes.
 */
enum class Permission(
    @param:StringRes val title: Int, @param:StringRes val detail: Int?, val optional: Boolean = false, val restricted: Boolean = false,
) {
    ACCESSIBILITY(R.string.permiso_accesibilidad, R.string.permiso_accesibilidad_detalle, restricted = true),

    /**
     * Que el celular no cierre Slipcast. No se puede preguntar si lo permite: falta cuando ya lo cerró. Va delante porque, a
     * quien llega por ese aviso, es lo primero que hay que enseñarle.
     */
    STAY(R.string.permiso_seguir, null),
    CAPTURE(R.string.permiso_captura, R.string.permiso_captura_detalle),

    /** Abrir la ventana que pide la captura sin que nadie toque el celular. Solo lo prohíbe Xiaomi. */
    WINDOWS(R.string.permiso_ventana, null),
    KEYBOARD(R.string.permiso_teclado, R.string.permiso_teclado_detalle),

    /** Android llama «grabar audio» a tomar lo que suena en el celular. El micrófono no se usa. */
    SOUND(R.string.permiso_sonido, R.string.permiso_sonido_detalle, optional = true),

    /** Leer las de las demás apps. Deja de ser opcional cuando la persona las enciende: ver [PermissionsState.needs]. */
    ALERTS(R.string.permiso_notificaciones, R.string.permiso_notificaciones_detalle, optional = true, restricted = true),
    NOTIFICATIONS(R.string.permiso_avisos, R.string.permiso_avisos_detalle),
    BATTERY(R.string.permiso_bateria, R.string.permiso_bateria_detalle),

    /** Solo lo puede dar el PC por el cable. Sirve para reactivar los demás sin ayuda. */
    SECURE_SETTINGS(R.string.permiso_ajustes, R.string.permiso_ajustes_detalle, optional = true),
}

/** También viaja tal cual al PC por el cable. */
@Serializable
data class PermissionsState(
    /** Concedida para siempre: Android no pregunta, ni siquiera tras reiniciar. */
    val capture: Boolean = false,
    val secureSettings: Boolean = false,
    val accessibility: Boolean = false,
    /** Verdadero también donde no hace falta teclado propio (Android 13 o posterior). */
    val ime: Boolean = false,
    val battery: Boolean = false,
    val notifications: Boolean = false,
    /** Verdadero también en las marcas que no lo prohíben. */
    val windows: Boolean = true,
    /** El celular no cierra Slipcast, que se sepa. Es cosa de la app: al PC no se le cuenta. */
    @Transient val stay: Boolean = true,
    /** La Protección avanzada de Android 17 no deja que nadie maneje este celular. El PC lo sabe por [CableAnswer]. */
    @Transient val shielded: Boolean = false,
    /** Se puede oír en el PC lo que suena aquí. El PC lo sabe cuando lo pide. */
    @Transient val sound: Boolean = false,
    /** Se pueden leer las notificaciones de las demás apps, y la persona las quiere en el PC. */
    @Transient val alerts: Boolean = false,
    @Transient val alertsWanted: Boolean = false,
    /** Falso si [capture] se aceptó a mano: Android volverá a preguntar. */
    @Transient val lasting: Boolean = true,
) {
    operator fun get(permission: Permission): Boolean = when (permission) {
        Permission.ACCESSIBILITY -> accessibility
        Permission.STAY -> stay
        Permission.CAPTURE -> capture
        Permission.WINDOWS -> windows
        Permission.KEYBOARD -> ime
        Permission.SOUND -> sound
        Permission.ALERTS -> alerts
        Permission.NOTIFICATIONS -> notifications
        Permission.BATTERY -> battery
        Permission.SECURE_SETTINGS -> secureSettings
    }

    /** Falta, y no solo por comodidad. */
    fun needs(permission: Permission) = !get(permission) && (!permission.optional || permission == Permission.ALERTS && alertsWanted)

    val missing: List<Permission> get() = Permission.entries.filter(::needs)

    /** A un ayudante nadie lo ve ni lo maneja: lo que solo sirve para eso no le falta. */
    fun forHelper() = copy(capture = true, secureSettings = true, accessibility = true, ime = true, windows = true)
}

/**
 * Estado de cada permiso y cómo arreglarlo. La interfaz observa [state], llama a [refresh]
 * al volver a primer plano y a [fix] cuando se pulsa en uno que falta.
 */
object Permissions {
    private val background = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val current = MutableStateFlow(PermissionsState())
    val state: StateFlow<PermissionsState> = current.asStateFlow()

    /** Los que tienen sentido en este celular. */
    fun relevant(state: PermissionsState, brand: Brand): List<Permission> = Permission.entries.filter {
        when (it) {
            Permission.KEYBOARD -> needsKeyboard
            Permission.WINDOWS -> brand.windows != null
            Permission.STAY -> !state.stay
            else -> true
        }
    }

    private val needsKeyboard get() = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU

    /** Este Android puede tener bloqueados los [Permission.restricted]. Si lo están no se puede preguntar. */
    val canBeLocked: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU

    fun refresh(context: Context): PermissionsState {
        val app = context.applicationContext
        return PermissionsState(
            capture = captureAllowed(app),
            secureSettings = canWriteSettings(app),
            accessibility = InputService.current.value != null,
            ime = !needsKeyboard || keyboardEnabled(app),
            battery = app.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(app.packageName),
            notifications = NotificationManagerCompat.from(app).areNotificationsEnabled(),
            windows = Brand.of(app).windows == null || windowsAllowed(app),
            shielded = shielded(app),
            sound = granted(app, RECORD_AUDIO),
            alerts = alertsAllowed(app),
        ).also { current.value = it }
    }

    /** Falso si solo puede darlo el PC por el cable, o si lo impide algo que activó la propia persona. */
    fun canFixHere(state: PermissionsState, permission: Permission): Boolean = when (permission) {
        Permission.SECURE_SETTINGS -> false
        Permission.ACCESSIBILITY -> !state.shielded
        else -> true
    }

    /** Lo concede sin más si puede; si no, lleva a la pantalla donde se concede. */
    fun fix(activity: Activity, permission: Permission) {
        val direct = permission == Permission.ACCESSIBILITY || permission == Permission.KEYBOARD
        if (!direct || !canWriteSettings(activity)) return lead(activity, permission)
        background.launch {
            if (!repair(activity)[permission] && !activity.isDestroyed) lead(activity, permission)
        }
    }

    private fun lead(activity: Activity, permission: Permission) {
        when (permission) {
            Permission.ACCESSIBILITY -> activity.open(accessibilitySettings(activity))
            Permission.CAPTURE -> activity.open(ProjectionActivity.intent(activity))
            Permission.KEYBOARD -> activity.open(Intent(Settings.ACTION_INPUT_METHOD_SETTINGS))
            Permission.SOUND -> if (!ask(activity, RECORD_AUDIO)) openInfo(activity)
            Permission.ALERTS -> openAlertAccess(activity)
            Permission.NOTIFICATIONS -> askForNotifications(activity)
            Permission.BATTERY -> askForBattery(activity)
            Permission.WINDOWS -> activity.openFirst(Brand.of(activity).windows)
            Permission.STAY -> activity.openFirst(Brand.of(activity).stay)
            Permission.SECURE_SETTINGS -> Unit
        }
    }

    /** La primera pantalla del fabricante que exista en esta versión. Si no hay ninguna, lo que Android sabe de Slipcast. */
    private fun Activity.openFirst(fix: Brand.Fix?) {
        if (fix?.doors.orEmpty().none { door -> runCatching { startActivity(door.intent(this)) }.isSuccess }) openInfo(this)
    }

    /** La fila de Slipcast o, si este celular no la abre suelta, la lista de todas. */
    private fun openAlertAccess(activity: Activity) {
        val own = Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS)
            .putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME, AlertListener.id(activity).flattenToString())
        if (runCatching { activity.startActivity(own) }.isFailure) activity.open(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
    }

    /** La información de Slipcast en los ajustes de Android. */
    fun openInfo(activity: Activity) =
        activity.open(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, "package:${activity.packageName}".toUri()))

    /** Donde se activa la depuración: si todavía no hay opciones de desarrollador, donde se consiguen. */
    fun openDebugging(activity: Activity) {
        val unlocked = Settings.Global.getInt(activity.contentResolver, Settings.Global.DEVELOPMENT_SETTINGS_ENABLED, 0) == 1
        activity.open(Intent(if (unlocked) Settings.ACTION_APPLICATION_DEVELOPMENT_SETTINGS else Settings.ACTION_DEVICE_INFO_SETTINGS))
    }

    /**
     * Reactiva la accesibilidad y el teclado propio con el permiso que da el PC, sin tocar los de
     * otras apps, y espera a que Android los ponga en marcha.
     */
    suspend fun repair(context: Context): PermissionsState {
        val app = context.applicationContext
        if (canWriteSettings(app)) {
            enableKeyboard(app)
            // Con la Protección avanzada, Android la apagaría otra vez.
            if (InputService.current.value == null && !shielded(app)) {
                if (accessibilityRequested(app)) {
                    // Figura como activa pero no corre: Android solo reacciona si la lista cambia.
                    writeAccessibility(app, ComponentList::remove)
                    delay(if (stubborn) 2_000 else 300)
                }
                enableAccessibility(app)
                stubborn = withTimeoutOrNull(4_000) { InputService.current.first { it != null } } == null
            }
        }
        return refresh(app)
    }

    /** El último intento no la puso en marcha. HyperOS necesita más tiempo entre quitarla y ponerla. */
    @Volatile private var stubborn = false

    fun canWriteSettings(context: Context): Boolean = granted(context, WRITE_SECURE_SETTINGS)

    private fun granted(context: Context, permission: String) =
        ContextCompat.checkSelfPermission(context, permission) == PERMISSION_GRANTED

    /** Activada en los ajustes, aunque Android todavía no la haya puesto en marcha. */
    fun accessibilityRequested(context: Context): Boolean =
        ComponentList.contains(read(context, Secure.ENABLED_ACCESSIBILITY_SERVICES), InputService.id(context))

    private fun alertsAllowed(context: Context) =
        context.getSystemService(NotificationManager::class.java).isNotificationListenerAccessGranted(AlertListener.id(context))

    /** La persona ya lo activó, aunque Android todavía no lo haya puesto en marcha. */
    fun activated(context: Context, permission: Permission): Boolean =
        if (permission == Permission.ACCESSIBILITY) accessibilityRequested(context) else refresh(context)[permission]

    fun captureAllowed(context: Context): Boolean =
        context.getSystemService(AppOpsManager::class.java)
            .checkOpNoThrow(OP_PROJECT_MEDIA, Process.myUid(), context.packageName) == AppOpsManager.MODE_ALLOWED

    /** Avisa si se concede o se quita el permiso de capturar o el de oír, que pueden no pasar por ninguna pantalla de la app. */
    internal fun watch(context: Context, listener: AppOpsManager.OnOpChangedListener) = context.getSystemService(AppOpsManager::class.java).run {
        for (op in listOf(OP_PROJECT_MEDIA, AppOpsManager.OPSTR_RECORD_AUDIO)) startWatchingMode(op, context.packageName, listener)
    }

    internal fun unwatch(context: Context, listener: AppOpsManager.OnOpChangedListener) =
        context.getSystemService(AppOpsManager::class.java).stopWatchingMode(listener)

    private fun keyboardEnabled(context: Context): Boolean {
        val id = RemoteIme.id(context)
        return context.getSystemService(InputMethodManager::class.java).enabledInputMethodList.any { it.id == id }
    }

    /** Los permisos de Xiaomi no tienen nombre público: se preguntan por su número. Donde no existen, no falta nada. */
    private fun windowsAllowed(context: Context): Boolean = runCatching {
        val check = AppOpsManager::class.java.getMethod("checkOpNoThrow", Int::class.java, Int::class.java, String::class.java)
        val ops = context.getSystemService(AppOpsManager::class.java)
        MIUI_WINDOWS.all { check.invoke(ops, it, Process.myUid(), context.packageName) == AppOpsManager.MODE_ALLOWED }
    }.getOrDefault(true)

    private fun shielded(context: Context): Boolean = Build.VERSION.SDK_INT >= Build.VERSION_CODES.CINNAMON_BUN &&
        runCatching { context.getSystemService(AdvancedProtectionManager::class.java).isAdvancedProtectionEnabled }.getOrDefault(false)

    private fun enableAccessibility(context: Context) {
        writeAccessibility(context, ComponentList::add)
        write(context, Secure.ACCESSIBILITY_ENABLED, "1")
    }

    private fun writeAccessibility(context: Context, change: (String?, String) -> String) {
        val list = read(context, Secure.ENABLED_ACCESSIBILITY_SERVICES)
        write(context, Secure.ENABLED_ACCESSIBILITY_SERVICES, change(list, InputService.id(context)))
    }

    private fun enableKeyboard(context: Context) {
        if (!needsKeyboard || keyboardEnabled(context)) return
        // Sin la lista actual no se escribe nada: quitaría los teclados del usuario.
        val list = read(context, Secure.ENABLED_INPUT_METHODS)?.takeIf { it.isNotBlank() } ?: return
        write(context, Secure.ENABLED_INPUT_METHODS, ComponentList.add(list, RemoteIme.id(context)))
    }

    private fun read(context: Context, name: String): String? =
        runCatching { Secure.getString(context.contentResolver, name) }.getOrNull()

    /** Hay fabricantes que lo impiden aunque el permiso esté dado. Se intenta al arrancar: fallar cerraría la app una y otra vez. */
    internal fun write(context: Context, name: String, value: String) {
        try {
            Secure.putString(context.contentResolver, name, value)
        } catch (e: RuntimeException) {
            Log.w(LOG_TAG, "este celular no deja cambiar $name: ${e.javaClass.simpleName}")
        }
    }

    /** Los extras, no documentados, hacen que Ajustes resalte la fila de Slipcast. */
    private fun accessibilitySettings(context: Context): Intent {
        val row = Bundle().apply { putString(ROW_KEY, InputService.id(context)) }
        return Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
            .putExtras(row)
            .putExtra(":settings:show_fragment_args", row)
    }

    private fun askForNotifications(activity: Activity) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU && ask(activity, POST_NOTIFICATIONS)) return
        activity.open(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, activity.packageName))
    }

    /** Nunca se le ha preguntado a la persona si quiere avisos, y Android no los enseñará hasta que diga que sí. */
    fun canOfferNotifications(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || NotificationManagerCompat.from(context).areNotificationsEnabled()) return false
        return asked(context).run { !contains(POST_NOTIFICATIONS) && !contains(OFFERED) }
    }

    /** Lo pregunta una sola vez, y conteste lo que conteste no la lleva a los ajustes: está haciendo otra cosa. Falso si no toca. */
    fun offerNotifications(activity: Activity): Boolean {
        if (!canOfferNotifications(activity)) return false
        asked(activity).edit { putBoolean(OFFERED, true) }
        return ask(activity, POST_NOTIFICATIONS, insist = false)
    }

    /**
     * Con la pregunta de Android. Falso si ya no la muestra, porque se negó dos veces: entonces toca ir a sus ajustes. [insist]: ir
     * también si contesta que no sin haberla enseñado.
     */
    private fun ask(activity: Activity, permission: String, insist: Boolean = true): Boolean {
        val refused = activity.shouldShowRequestPermissionRationale(permission)
        val canAsk = !granted(activity, permission) && (refused || !asked(activity).contains(permission))
        if (canAsk) {
            asked(activity).edit { putBoolean(permission, true) }
            question = Question(permission, refused, insist, SystemClock.elapsedRealtime())
            activity.requestPermissions(arrayOf(permission), 1)
        }
        return canAsk
    }

    /** Los que ya se pidieron y no se concedieron. */
    private fun asked(context: Context) = context.getSharedPreferences("permisos", Context.MODE_PRIVATE)

    /** La pregunta de Android que está a la vista. [refused]: ya se había negado una vez. */
    private class Question(val permission: String, val refused: Boolean, val insist: Boolean, val at: Long)

    private var question: Question? = null

    /** Android contestó a lo que se pidió con [ask]. */
    fun answered(activity: Activity) {
        val last = question ?: return
        val permission = last.permission
        question = null
        val undecided = !last.refused && !activity.shouldShowRequestPermissionRationale(permission)
        when {
            // Si vuelve a faltar, por darlo «solo esta vez», se podrá preguntar otra vez.
            granted(activity, permission) -> asked(activity).edit { remove(permission) }
            !undecided -> Unit
            // Contestó que no sin preguntar: la persona lo tiene apagado en los ajustes.
            SystemClock.elapsedRealtime() - last.at < UNSEEN_MS -> if (last.insist) openInfo(activity)
            // Se cerró sin contestar, y eso no es una negativa.
            else -> asked(activity).edit { remove(permission) }
        }
    }

    /** Ya se le pidió a la persona oír este celular en el PC, y no quiso. */
    fun soundAsked(context: Context): Boolean = asked(context).contains(RECORD_AUDIO)

    // La app no va a la tienda y necesita seguir conectada: es el caso para el que existe esta pantalla.
    @SuppressLint("BatteryLife")
    private fun askForBattery(activity: Activity) = activity.open(
        Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, "package:${activity.packageName}".toUri()),
    )

    private fun Activity.open(intent: Intent) {
        try {
            startActivity(intent)
        } catch (_: ActivityNotFoundException) {
            startActivity(Intent(Settings.ACTION_SETTINGS))
        }
    }

    internal fun shortId(context: Context, service: Class<*>): String =
        ComponentName(context, service).flattenToShortString()

    /** Junto a los que ya se pidieron: que los avisos se ofrecieron una vez, aunque se cerrara la pregunta sin contestar. */
    private const val OFFERED = "avisos_ofrecidos"

    /** `AppOpsManager.OPSTR_PROJECT_MEDIA`, que no es pública. */
    private const val OP_PROJECT_MEDIA = "android:project_media"

    /** Abrir una ventana sin estar a la vista, y abrirla con la pantalla bloqueada. */
    private val MIUI_WINDOWS = listOf(10021, 10020)
    private const val ROW_KEY = ":settings:fragment_args_key"

    /** Nadie lee y contesta una pregunta en menos. */
    private const val UNSEEN_MS = 400L
}
