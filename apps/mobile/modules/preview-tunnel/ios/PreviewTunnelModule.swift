// Relays one authorized dev server preview over the daemon's WebSocket tunnel on a loopback port.
// JavaScript only receives the port. The bearer and tunnel path stay in native memory.
import ExpoModulesCore
import Foundation
import Network

private let tunnelPrefix = "/api/preview-tunnel/"
private let chunkSize = 16 * 1024
private let maxMessageSize = 1024 * 1024
private let maxConnections = 64
private let connectTimeoutSeconds = 10.0
private let tunnelTokenCharacters = Set(
  "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_-")

/// Builds the tunnel WebSocket URL on the paired origin. Returns nil for anything except
/// an http(s) origin without credentials and one `/api/preview-tunnel/<token>` path.
func previewTunnelURL(httpBaseUrl: String, tunnelPath: String) -> URL? {
  guard tunnelPath.hasPrefix(tunnelPrefix) else { return nil }
  let tunnelToken = tunnelPath.dropFirst(tunnelPrefix.count)
  guard !tunnelToken.isEmpty, tunnelToken.allSatisfy({ tunnelTokenCharacters.contains($0) })
  else { return nil }
  guard var components = URLComponents(string: httpBaseUrl),
    let host = components.host, !host.isEmpty,
    components.user == nil, components.password == nil
  else { return nil }
  switch components.scheme?.lowercased() {
  case "http": components.scheme = "ws"
  case "https": components.scheme = "wss"
  default: return nil
  }
  components.percentEncodedPath = tunnelPath
  components.percentEncodedQuery = nil
  components.percentEncodedFragment = nil
  return components.url
}

/// Accepts only visible ASCII so the bearer cannot inject header lines.
func isValidBearerToken(_ token: String) -> Bool {
  !token.isEmpty && token.unicodeScalars.allSatisfy { (0x21...0x7e).contains($0.value) }
}

private func isLoopback(_ endpoint: NWEndpoint) -> Bool {
  guard case let .hostPort(host, _) = endpoint else { return false }
  switch host {
  case let .ipv4(address): return address.isLoopback
  case let .ipv6(address): return address.isLoopback
  default: return false
  }
}

public final class PreviewTunnelModule: Module {
  private let lock = NSLock()
  private var relays: [Int: PreviewRelay] = [:]
  private var isDestroyed = false

  public func definition() -> ModuleDefinition {
    Name("PreviewTunnel")

    AsyncFunction("open") {
      (httpBaseUrl: String, bearerToken: String, tunnelPath: String, promise: Promise) in
      guard let url = previewTunnelURL(httpBaseUrl: httpBaseUrl, tunnelPath: tunnelPath),
        isValidBearerToken(bearerToken)
      else {
        promise.reject("ERR_PREVIEW_TUNNEL", "Invalid preview tunnel.")
        return
      }
      var request = URLRequest(url: url)
      request.setValue("Bearer \(bearerToken)", forHTTPHeaderField: "Authorization")
      let relay: PreviewRelay
      do {
        relay = try PreviewRelay(request: request)
      } catch {
        promise.reject("ERR_PREVIEW_TUNNEL", "Could not bind a loopback preview port.")
        return
      }
      relay.open { [weak self] port in
        guard let self, let port, self.register(relay, localPort: Int(port)) else {
          relay.close()
          promise.reject("ERR_PREVIEW_TUNNEL", "Could not open a loopback preview port.")
          return
        }
        promise.resolve(Int(port))
      }
    }

    AsyncFunction("close") { (localPort: Int) in
      let relay = self.unregister(localPort)
      relay?.close()
    }

    OnDestroy {
      self.closeAll()
    }
  }

  private func register(_ relay: PreviewRelay, localPort: Int) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    if isDestroyed { return false }
    relays[localPort] = relay
    return true
  }

  private func unregister(_ localPort: Int) -> PreviewRelay? {
    lock.lock()
    defer { lock.unlock() }
    return relays.removeValue(forKey: localPort)
  }

  private func closeAll() {
    lock.lock()
    isDestroyed = true
    let open = Array(relays.values)
    relays.removeAll()
    lock.unlock()
    for relay in open { relay.close() }
  }
}

/// Owns one loopback listener and its relayed connections. All state is confined to `queue`,
/// which is also the URL session's delegate queue.
final class PreviewRelay: NSObject, URLSessionWebSocketDelegate {
  private let queue = DispatchQueue(label: "com.kingscode.preview-tunnel")
  private let request: URLRequest
  private let listener: NWListener
  private var connections: [Int: PreviewRelayConnection] = [:]
  private var onReady: ((UInt16?) -> Void)?
  private var isClosed = false

  private lazy var session: URLSession = {
    let configuration = URLSessionConfiguration.ephemeral
    configuration.httpCookieAcceptPolicy = .never
    configuration.httpShouldSetCookies = false
    configuration.httpCookieStorage = nil
    configuration.urlCredentialStorage = nil
    configuration.urlCache = nil
    configuration.waitsForConnectivity = false
    let delegateQueue = OperationQueue()
    delegateQueue.maxConcurrentOperationCount = 1
    delegateQueue.underlyingQueue = queue
    return URLSession(configuration: configuration, delegate: self, delegateQueue: delegateQueue)
  }()

  init(request: URLRequest) throws {
    let parameters = NWParameters.tcp
    // Bind to IPv4 loopback only, so other devices on the network cannot reach the preview.
    parameters.requiredLocalEndpoint = .hostPort(host: .ipv4(.loopback), port: .any)
    listener = try NWListener(using: parameters)
    self.request = request
    super.init()
  }

  /// Starts listening and reports the bound port, or nil when the listener cannot start.
  func open(_ completion: @escaping (UInt16?) -> Void) {
    queue.async { [self] in
      onReady = completion
      listener.stateUpdateHandler = { [weak self] state in self?.listenerChanged(state) }
      listener.newConnectionHandler = { [weak self] tcp in self?.accept(tcp) }
      listener.start(queue: queue)
    }
  }

  /// Stops the listener and every relayed connection. Safe to call more than once.
  func close() {
    queue.async { [self] in closeNow() }
  }

  private func listenerChanged(_ state: NWListener.State) {
    switch state {
    case .ready:
      finishOpen(listener.port?.rawValue)
    case .failed, .waiting, .cancelled:
      closeNow()
    default:
      break
    }
  }

  private func finishOpen(_ port: UInt16?) {
    let completion = onReady
    onReady = nil
    completion?(port)
  }

  private func accept(_ tcp: NWConnection) {
    // Defense in depth on top of the loopback bind.
    guard !isClosed, connections.count < maxConnections, isLoopback(tcp.endpoint) else {
      tcp.cancel()
      return
    }
    let socket = session.webSocketTask(with: request)
    socket.maximumMessageSize = maxMessageSize
    let taskIdentifier = socket.taskIdentifier
    let connection = PreviewRelayConnection(tcp: tcp, socket: socket, queue: queue) {
      [weak self] in
      self?.connections.removeValue(forKey: taskIdentifier)
    }
    connections[taskIdentifier] = connection
    connection.start()
  }

  private func closeNow() {
    if isClosed { return }
    isClosed = true
    finishOpen(nil)
    listener.stateUpdateHandler = nil
    listener.newConnectionHandler = nil
    listener.cancel()
    let open = Array(connections.values)
    connections.removeAll()
    for connection in open { connection.close() }
    // Also releases the session's strong reference to this delegate.
    session.invalidateAndCancel()
  }

  func urlSession(
    _ session: URLSession, webSocketTask: URLSessionWebSocketTask,
    didOpenWithProtocol negotiatedProtocol: String?
  ) {
    connections[webSocketTask.taskIdentifier]?.didOpen()
  }

  func urlSession(
    _ session: URLSession, webSocketTask: URLSessionWebSocketTask,
    didCloseWith closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?
  ) {
    connections[webSocketTask.taskIdentifier]?.close()
  }

  func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
    connections[task.taskIdentifier]?.close()
  }

  func urlSession(
    _ session: URLSession, task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest,
    completionHandler: @escaping (URLRequest?) -> Void
  ) {
    // Never carry the bearer to another location.
    completionHandler(nil)
  }
}

/// Pipes bytes between one loopback TCP connection and one tunnel WebSocket. Each direction
/// waits for its write before reading more, so neither side buffers without bound.
final class PreviewRelayConnection {
  private let tcp: NWConnection
  private let socket: URLSessionWebSocketTask
  private let queue: DispatchQueue
  private let onClose: () -> Void
  private var connectTimeout: DispatchWorkItem?
  private var isOpen = false
  private var isClosed = false

  init(
    tcp: NWConnection, socket: URLSessionWebSocketTask, queue: DispatchQueue,
    onClose: @escaping () -> Void
  ) {
    self.tcp = tcp
    self.socket = socket
    self.queue = queue
    self.onClose = onClose
  }

  func start() {
    tcp.stateUpdateHandler = { [weak self] state in
      switch state {
      case .failed, .cancelled: self?.close()
      default: break
      }
    }
    tcp.start(queue: queue)
    socket.resume()
    let timeout = DispatchWorkItem { [weak self] in self?.close() }
    connectTimeout = timeout
    queue.asyncAfter(deadline: .now() + connectTimeoutSeconds, execute: timeout)
  }

  func didOpen() {
    if isClosed || isOpen { return }
    isOpen = true
    connectTimeout?.cancel()
    connectTimeout = nil
    readTcp()
    readSocket()
  }

  func close() {
    if isClosed { return }
    isClosed = true
    connectTimeout?.cancel()
    connectTimeout = nil
    tcp.stateUpdateHandler = nil
    tcp.cancel()
    socket.cancel(with: .normalClosure, reason: nil)
    onClose()
  }

  private func readTcp() {
    tcp.receive(minimumIncompleteLength: 1, maximumLength: chunkSize) {
      [weak self] data, _, isComplete, error in
      guard let self, !self.isClosed else { return }
      let isFinished = isComplete || error != nil
      guard let data, !data.isEmpty else {
        if isFinished { self.close() } else { self.readTcp() }
        return
      }
      self.socket.send(.data(data)) { [weak self] sendError in
        self?.queue.async {
          guard let self, !self.isClosed else { return }
          if sendError != nil || isFinished { self.close() } else { self.readTcp() }
        }
      }
    }
  }

  private func readSocket() {
    socket.receive { [weak self] result in
      self?.queue.async {
        guard let self, !self.isClosed else { return }
        // The tunnel carries only binary TCP bytes. A text frame or error ends the connection.
        guard case let .success(.data(data)) = result else {
          self.close()
          return
        }
        self.tcp.send(
          content: data,
          completion: .contentProcessed { [weak self] error in
            guard let self, !self.isClosed else { return }
            if error != nil { self.close() } else { self.readSocket() }
          })
      }
    }
  }
}
