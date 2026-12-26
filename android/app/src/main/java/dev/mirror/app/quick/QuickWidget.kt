package dev.mirror.app.quick

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.widget.RemoteViews
import dev.mirror.app.R
import dev.mirror.app.core.Glance
import dev.mirror.app.graph
import dev.mirror.app.spoken

/**
 * El PC en la pantalla de inicio: su figura, su nombre y cómo está. Al tocarlo se entra o se le despierta.
 * Android no lo despierta nunca: se vuelve a dibujar cuando cambia algo de eso, y solo entonces.
 */
class QuickWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) =
        manager.updateAppWidget(ids, draw(context, context.graph.quick?.glance?.value))

    companion object {
        fun show(context: Context, glance: Glance?) {
            // Null donde no hay pantalla de inicio que los admita.
            val manager: AppWidgetManager = AppWidgetManager.getInstance(context) ?: return
            val ids = manager.getAppWidgetIds(ComponentName(context, QuickWidget::class.java))
            if (ids.isNotEmpty()) manager.updateAppWidget(ids, draw(context, glance))
        }

        private fun draw(context: Context, glance: Glance?) = RemoteViews(context.packageName, R.layout.quick_widget).apply {
            val name = glance?.name ?: context.getString(R.string.app_name)
            val state = context.spoken().getString(glance?.mood.text)
            setImageViewResource(R.id.quick_figura, glance?.mood.figure)
            setTextViewText(R.id.quick_nombre, name)
            setTextViewText(R.id.quick_estado, state)
            setContentDescription(android.R.id.background, "$name. $state")
            val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
            setOnClickPendingIntent(android.R.id.background, PendingIntent.getActivity(context, 0, Quick.open(context, glance), flags))
        }
    }
}
