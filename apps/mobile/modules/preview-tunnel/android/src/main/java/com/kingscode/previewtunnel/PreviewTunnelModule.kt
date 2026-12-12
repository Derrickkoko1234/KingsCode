// Relays one authorized dev server preview over the daemon's WebSocket tunnel on a loopback port.
// JavaScript only receives the port. The bearer and tunnel path stay in native memory.
package com.kingscode.previewtunnel

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.io.Closeable
import java.io.IOException
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.WebSocket
import okhttp3.WebSocketListener
import okio.ByteString
import okio.ByteString.Companion.toByteString

private const val TUNNEL_PREFIX = "/api/preview-tunnel/"
private const val CHUNK_SIZE = 16 * 1024
private const val MAX_QUEUED_BYTES = 4L * CHUNK_SIZE
private const val MAX_CONNECTIONS = 64
private const val CONNECT_TIMEOUT_SECONDS = 10L
private val TUNNEL_TOKEN = Regex("[A-Za-z0-9_-]+")
// Visible ASCII only, so the bearer cannot inject header lines.
private val BEARER_TOKEN = Regex("[!-~]+")
private val LOOPBACK: InetAddress = InetAddress.getByAddress(byteArrayOf(127, 0, 0, 1))

/**
 * Builds the tunnel URL on the paired origin. Returns null for anything except an http(s)
 * origin without credentials and one `/api/preview-tunnel/<token>` path.
 */
internal fun previewTunnelUrl(httpBaseUrl: String, tunnelPath: String): HttpUrl? {
  val base = httpBaseUrl.toHttpUrlOrNull() ?: return null
  if (base.username.isNotEmpty() || base.password.isNotEmpty()) return null
  if (!tunnelPath.startsWith(TUNNEL_PREFIX)) return null
  if (!TUNNEL_TOKEN.matches(tunnelPath.substring(TUNNEL_PREFIX.length))) return null
  return base.newBuilder().encodedPath(tunnelPath).query(null).fragment(null).build()
}

private fun Closeable.closeQuietly() {
  try {
    close()
  } catch (_: IOException) {
  }
}

/** Exposes loopback ports only. Each port relays to the one tunnel it was opened for. */
class PreviewTunnelModule : Module() {
  private val relays = mutableMapOf<Int, PreviewRelay>()
  private var isDestroyed = false

  // A private client: no cookie jar, cache, or redirects, unlike React Native's shared one.
  private val client by lazy {
    OkHttpClient.Builder()
      .followRedirects(false)
      .followSslRedirects(false)
      .retryOnConnectionFailure(false)
      .connectTimeout(CONNECT_TIMEOUT_SECONDS, TimeUnit.SECONDS)
      // Bounds the upgrade only. OkHttp ends the call timeout once the socket is upgraded.
      .callTimeout(CONNECT_TIMEOUT_SECONDS, TimeUnit.SECONDS)
      // Hot reload sockets can stay idle for a long time.
      .readTimeout(0, TimeUnit.MILLISECONDS)
      .build()
  }

  override fun definition() = ModuleDefinition {
    Name("PreviewTunnel")

    AsyncFunction("open") { httpBaseUrl: String, bearerToken: String, tunnelPath: String ->
      val url = previewTunnelUrl(httpBaseUrl, tunnelPath)
        ?: throw IllegalArgumentException("Invalid preview tunnel.")
      if (!BEARER_TOKEN.matches(bearerToken)) {
        throw IllegalArgumentException("Invalid preview tunnel.")
      }
      val request = Request.Builder().url(url).header("Authorization", "Bearer $bearerToken").build()
      val relay = PreviewRelay(client, request)
      val isRegistered = synchronized(relays) {
        if (isDestroyed) {
          false
        } else {
          relays[relay.localPort] = relay
          true
        }
      }
      if (!isRegistered) {
        relay.close()
        throw IllegalStateException("Preview tunnels are shutting down.")
      }
      relay.start()
      relay.localPort
    }

    AsyncFunction("close") { localPort: Int ->
      val relay = synchronized(relays) { relays.remove(localPort) }
      relay?.close()
      Unit
    }

    OnDestroy {
      val open = synchronized(relays) {
        isDestroyed = true
        relays.values.toList().also { relays.clear() }
      }
      open.forEach { it.close() }
    }
  }
}

/** Owns one loopback listener and its relayed connections until closed. */
internal class PreviewRelay(private val client: OkHttpClient, private val request: Request) {
  // Bound to 127.0.0.1 only, so other devices on the network cannot reach the preview.
  private val server = ServerSocket(0, MAX_CONNECTIONS, LOOPBACK)
  private val connections = mutableSetOf<RelayConnection>()
  @Volatile private var isClosed = false

  val localPort: Int = server.localPort

  fun start() {
    thread(name = "preview-tunnel-accept", isDaemon = true) { acceptConnections() }
  }

  /** Stops the listener and every relayed connection. Safe to call more than once. */
  fun close() {
    val open = synchronized(this) {
      isClosed = true
      connections.toList().also { connections.clear() }
    }
    server.closeQuietly()
    open.forEach { it.close() }
  }

  private fun acceptConnections() {
    while (!isClosed) {
      val socket = try {
        server.accept()
      } catch (_: IOException) {
        break
      }
      // Defense in depth on top of the loopback bind.
      if (!socket.inetAddress.isLoopbackAddress) {
        socket.closeQuietly()
        continue
      }
      val connection = RelayConnection(socket) { closed -> synchronized(this) { connections.remove(closed) } }
      val isAccepted = synchronized(this) {
        !isClosed && connections.size < MAX_CONNECTIONS && connections.add(connection)
      }
      if (isAccepted) connection.connect(client, request) else socket.closeQuietly()
    }
    server.closeQuietly()
  }
}

/** Pipes bytes between one loopback TCP connection and one tunnel WebSocket. */
internal class RelayConnection(
  private val socket: Socket,
  private val onClose: (RelayConnection) -> Unit,
) : WebSocketListener() {
  private val isClosed = AtomicBoolean(false)
  @Volatile private var webSocket: WebSocket? = null

  fun connect(client: OkHttpClient, request: Request) {
    webSocket = client.newWebSocket(request, this)
    // A close that raced the assignment above could not reach the socket yet.
    if (isClosed.get()) webSocket?.cancel()
  }

  fun close() {
    if (!isClosed.compareAndSet(false, true)) return
    socket.closeQuietly()
    webSocket?.close(1000, null)
    onClose(this)
  }

  override fun onOpen(webSocket: WebSocket, response: Response) {
    if (isClosed.get()) {
      webSocket.cancel()
      return
    }
    thread(name = "preview-tunnel-tcp", isDaemon = true) { forwardTcp(webSocket) }
  }

  // Writing on OkHttp's reader thread stops reading frames until the WebView drains them.
  override fun onMessage(webSocket: WebSocket, bytes: ByteString) {
    try {
      bytes.write(socket.getOutputStream())
      socket.getOutputStream().flush()
    } catch (_: IOException) {
      close()
    }
  }

  // The tunnel carries only binary TCP bytes.
  override fun onMessage(webSocket: WebSocket, text: String) = close()

  override fun onClosing(webSocket: WebSocket, code: Int, reason: String) = close()

  override fun onFailure(webSocket: WebSocket, t: Throwable, response: Response?) = close()

  private fun forwardTcp(webSocket: WebSocket) {
    val buffer = ByteArray(CHUNK_SIZE)
    try {
      val input = socket.getInputStream()
      while (!isClosed.get()) {
        val read = input.read(buffer)
        if (read <= 0) break
        // OkHttp queues sends without blocking. Wait so a fast upload cannot buffer without bound.
        while (webSocket.queueSize() > MAX_QUEUED_BYTES && !isClosed.get()) Thread.sleep(5)
        if (!webSocket.send(buffer.toByteString(0, read))) break
      }
    } catch (_: IOException) {
    } catch (_: InterruptedException) {
    }
    close()
  }
}
