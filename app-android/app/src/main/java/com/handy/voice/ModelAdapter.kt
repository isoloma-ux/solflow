package com.handy.voice

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView

/** «174 МБ» или «1.2 ГБ» — байты в списке моделей читать невозможно. */
fun formatSize(bytes: Long): String {
    val mb = bytes / 1_048_576.0
    val russian = java.util.Locale.getDefault().language == "ru"
    val gbUnit = if (russian) "ГБ" else "GB"
    val mbUnit = if (russian) "МБ" else "MB"
    return if (mb >= 1024) "%.1f %s".format(mb / 1024, gbUnit) else "%.0f %s".format(mb, mbUnit)
}

internal class ModelAdapter(
    private val onTap: (CatalogModel) -> Unit,
    private val onUse: (CatalogModel, ModelFile) -> Unit,
    private val onStreamingAction: () -> Unit,
) : RecyclerView.Adapter<ModelAdapter.Holder>() {

    data class StreamingRow(val bytes: Long, val downloaded: Boolean, val active: Boolean, val progress: Int?)

    private var items: List<CatalogModel> = emptyList()
    private var downloaded: Set<String> = emptySet()
    private var active: String? = null
    private var streaming: StreamingRow? = null

    fun submit(items: List<CatalogModel>, downloaded: Set<String>, active: String?, streaming: StreamingRow?) {
        this.items = items
        this.downloaded = downloaded
        this.active = active
        this.streaming = streaming
        notifyDataSetChanged()
    }

    override fun getItemCount() = items.size + if (streaming == null) 0 else 1

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int) =
        Holder(LayoutInflater.from(parent.context).inflate(R.layout.item_model, parent, false))

    override fun onBindViewHolder(holder: Holder, position: Int) {
        val live = streaming
        if (live != null && position == 0) {
            bindStreaming(holder, live)
            return
        }
        val m = items[if (live == null) position else position - 1]
        val ctx = holder.itemView.context
        holder.action.visibility = View.GONE
        holder.action.setOnClickListener(null)

        holder.name.text = m.name
        holder.description.text = m.description

        // Скорость важнее числа языков: языки уже названы в описании, а вот
        // насколько модель пригодна для диктовки, иначе не понять.
        holder.meta.text = ctx.getString(
            R.string.model_meta_one,
            m.speedNote,
            formatSize(m.defaultFile.sizeBytes),
        )

        val isActive = m.files.any { it.filename == active }
        val isDownloaded = m.files.any { it.filename in downloaded }

        // Зелёная пометка у всего скачанного, а не только у активной модели:
        // так сразу видно, что уже лежит на телефоне.
        holder.bullet.visibility = if (isDownloaded) View.VISIBLE else View.GONE
        when {
            isActive -> {
                holder.state.visibility = View.VISIBLE
                holder.state.setText(
                    if (LiveDictation.enabled(ctx) && GigaAmV4Models.hasBundle(ctx)) R.string.gigaam_v4_recordings_model
                    else R.string.active,
                )
            }
            isDownloaded -> {
                holder.state.visibility = View.VISIBLE
                holder.state.setText(R.string.downloaded)
            }
            else -> holder.state.visibility = View.GONE
        }

        // Скачанные версии показываем прямо в карточке и даём переключать
        // тапом: иначе не видно, что версий несколько, и приходится лезть в
        // окно загрузки, чтобы это узнать.
        val here = m.files.filter { it.filename in downloaded }
        holder.versions.removeAllViews()
        holder.versions.visibility = if (here.isEmpty()) View.GONE else View.VISIBLE
        holder.versionsLabel.visibility = holder.versions.visibility

        val inflater = LayoutInflater.from(ctx)
        for (file in here) {
            val chip = inflater.inflate(R.layout.item_version, holder.versions, false) as TextView
            chip.text = ctx.getString(
                R.string.version_chip, file.quant, formatSize(file.sizeBytes),
            )
            val on = file.filename == active
            chip.setTextColor(ctx.getColor(if (on) R.color.ink else R.color.fog))
            chip.setBackgroundResource(if (on) R.drawable.bg_tab_active else 0)
            chip.setOnClickListener { if (!on) onUse(m, file) }
            holder.versions.addView(chip)
        }

        holder.itemView.setOnClickListener { onTap(m) }
    }

    private fun bindStreaming(holder: Holder, model: StreamingRow) {
        val context = holder.itemView.context
        holder.name.setText(R.string.gigaam_v4_model_name)
        holder.description.setText(R.string.gigaam_v4_model_description)
        holder.meta.text = if (model.progress != null) {
            context.getString(R.string.gigaam_v4_downloading, model.progress)
        } else {
            context.getString(R.string.model_meta_one, context.getString(R.string.gigaam_v4_languages), formatSize(model.bytes))
        }
        holder.bullet.visibility = if (model.downloaded) View.VISIBLE else View.GONE
        holder.state.visibility = if (model.downloaded) View.VISIBLE else View.GONE
        holder.state.setText(if (model.active) R.string.active else R.string.downloaded)
        holder.versions.visibility = View.GONE
        holder.versionsLabel.visibility = View.GONE
        holder.itemView.setOnClickListener(null)
        holder.itemView.isClickable = false
        holder.action.visibility = if (model.active) View.GONE else View.VISIBLE
        holder.action.setText(when {
            model.progress != null -> R.string.download_cancel
            model.downloaded -> R.string.quant_use
            else -> R.string.gigaam_v4_install
        })
        holder.action.setOnClickListener { onStreamingAction() }
    }

    class Holder(v: View) : RecyclerView.ViewHolder(v) {
        val bullet: View = v.findViewById(R.id.bullet)
        val name: TextView = v.findViewById(R.id.name)
        val state: TextView = v.findViewById(R.id.state)
        val description: TextView = v.findViewById(R.id.description)
        val meta: TextView = v.findViewById(R.id.meta)
        val versions: LinearLayout = v.findViewById(R.id.versions)
        val versionsLabel: TextView = v.findViewById(R.id.versionsLabel)
        val action: TextView = v.findViewById(R.id.modelAction)
    }
}
