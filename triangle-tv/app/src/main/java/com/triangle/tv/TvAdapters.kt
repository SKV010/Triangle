package com.triangle.tv

import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.recyclerview.widget.DiffUtil
import androidx.recyclerview.widget.ListAdapter
import androidx.recyclerview.widget.RecyclerView
import com.triangle.app.ffi.FeedEntry
import com.triangle.app.ffi.cleanMediaTitle
import com.triangle.app.ffi.extractFormatLabel
import com.triangle.app.ffi.formatBytes

data class PeerRowItem(
    val nodeId: String?,
    val title: String,
    val subtitle: String,
    val selected: Boolean,
)

fun View.attachTvFocusScale(scale: Float = 1.03f, durationMs: Long = 120L) {
    setOnFocusChangeListener { v, hasFocus ->
        v.animate()
            .scaleX(if (hasFocus) scale else 1.0f)
            .scaleY(if (hasFocus) scale else 1.0f)
            .setDuration(durationMs)
            .start()
    }
}

class PeerAdapter(
    private val onSelectPeer: (String?) -> Unit,
) : ListAdapter<PeerRowItem, PeerAdapter.PeerViewHolder>(DIFF) {

    init {
        setHasStableIds(true)
    }

    override fun getItemId(position: Int): Long {
        val key = getItem(position).nodeId ?: "__ALL_PEERS__"
        return key.hashCode().toLong()
    }

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): PeerViewHolder {
        val view = LayoutInflater.from(parent.context).inflate(R.layout.item_peer, parent, false)
        view.attachTvFocusScale(scale = 1.02f)
        return PeerViewHolder(view)
    }

    override fun onBindViewHolder(holder: PeerViewHolder, position: Int) {
        val item = getItem(position)
        holder.bind(item, onSelectPeer)
    }

    class PeerViewHolder(itemView: View) : RecyclerView.ViewHolder(itemView) {
        private val dot: View = itemView.findViewById(R.id.peerDot)
        private val nameText: TextView = itemView.findViewById(R.id.peerNameText)
        private val hostText: TextView = itemView.findViewById(R.id.peerHostText)

        fun bind(item: PeerRowItem, onSelectPeer: (String?) -> Unit) {
            itemView.isSelected = item.selected
            dot.visibility = if (item.nodeId == null) View.GONE else View.VISIBLE
            nameText.text = item.title
            hostText.text = item.subtitle
            itemView.setOnClickListener { onSelectPeer(item.nodeId) }
        }
    }

    companion object {
        private val DIFF = object : DiffUtil.ItemCallback<PeerRowItem>() {
            override fun areItemsTheSame(oldItem: PeerRowItem, newItem: PeerRowItem): Boolean =
                oldItem.nodeId == newItem.nodeId

            override fun areContentsTheSame(oldItem: PeerRowItem, newItem: PeerRowItem): Boolean =
                oldItem == newItem
        }
    }
}

class MediaCardAdapter(
    private val onPlayItem: (FeedEntry) -> Unit,
    private val onFocusItem: (FeedEntry) -> Unit,
) : ListAdapter<FeedEntry, MediaCardAdapter.MediaViewHolder>(DIFF) {

    init {
        setHasStableIds(true)
    }

    override fun getItemId(position: Int): Long =
        getItem(position).stableKey.hashCode().toLong()

    override fun onCreateViewHolder(parent: ViewGroup, viewType: Int): MediaViewHolder {
        val view = LayoutInflater.from(parent.context).inflate(R.layout.item_media_card, parent, false)
        return MediaViewHolder(view)
    }

    override fun onBindViewHolder(holder: MediaViewHolder, position: Int) {
        val entry = getItem(position)
        holder.bind(entry, onPlayItem, onFocusItem)
    }

    class MediaViewHolder(itemView: View) : RecyclerView.ViewHolder(itemView) {
        private val formatPill: TextView = itemView.findViewById(R.id.mediaFormatPill)
        private val sizeText: TextView = itemView.findViewById(R.id.mediaSizeText)
        private val titleText: TextView = itemView.findViewById(R.id.mediaTitleText)
        private val peerText: TextView = itemView.findViewById(R.id.mediaPeerText)

        fun bind(
            entry: FeedEntry,
            onPlayItem: (FeedEntry) -> Unit,
            onFocusItem: (FeedEntry) -> Unit,
        ) {
            formatPill.text = extractFormatLabel(entry.item)
            sizeText.text = formatBytes(entry.item.sizeBytes)
            titleText.text = cleanMediaTitle(entry.item.title)
            peerText.text = "From ${entry.peerName}"

            itemView.setOnClickListener { onPlayItem(entry) }
            itemView.setOnFocusChangeListener { v, hasFocus ->
                v.animate()
                    .scaleX(if (hasFocus) 1.03f else 1.0f)
                    .scaleY(if (hasFocus) 1.03f else 1.0f)
                    .setDuration(120L)
                    .start()
                if (hasFocus) {
                    onFocusItem(entry)
                }
            }
        }
    }

    companion object {
        private val DIFF = object : DiffUtil.ItemCallback<FeedEntry>() {
            override fun areItemsTheSame(oldItem: FeedEntry, newItem: FeedEntry): Boolean =
                oldItem.stableKey == newItem.stableKey

            override fun areContentsTheSame(oldItem: FeedEntry, newItem: FeedEntry): Boolean =
                oldItem == newItem
        }
    }
}
