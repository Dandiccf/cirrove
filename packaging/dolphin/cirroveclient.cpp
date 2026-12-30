#include "cirroveclient.h"

#include <QDir>
#include <QFileInfo>
#include <QHash>
#include <QJsonArray>
#include <QJsonDocument>
#include <QLocalSocket>
#include <QPointer>
#include <QRegularExpression>
#include <QTimer>
#include <algorithm>
#include <unistd.h>
#include <utility>

namespace CirroveDolphin {
namespace {

bool pluginProvider(const QString &provider) {
  // Same segment grammar and bounds as the plugin protocol.
  static const QRegularExpression id(QStringLiteral(
      R"(\Aext(?:\.[a-z0-9](?:[a-z0-9-]{0,30}[a-z0-9])?){2}\z)"));
  return id.match(provider).hasMatch();
}

constexpr qsizetype MaxControlRequestBytes = 8192;

QByteArray requestLine(const QString &verb, const QJsonObject &body) {
  QByteArray line = verb.toUtf8();
  if (!body.isEmpty()) {
    line += ' ';
    line += QJsonDocument(body).toJson(QJsonDocument::Compact);
  }
  line += '\n';
  return line;
}

std::optional<QJsonObject> decodeReply(const QByteArray &bytes) {
  QJsonParseError error;
  const auto document = QJsonDocument::fromJson(bytes, &error);
  if (error.error != QJsonParseError::NoError || !document.isObject()) {
    return std::nullopt;
  }
  return document.object();
}

class AsyncRequest final : public QObject {
public:
  AsyncRequest(QObject *owner, const QString &verb, const QJsonObject &body,
               MutationReplyHandler handler, int timeoutMs)
      : QObject(owner), handler_(std::move(handler)) {
    const auto line = requestLine(verb, body);
    if (line.size() > MaxControlRequestBytes) {
      QTimer::singleShot(0, this, [this] { finish(std::nullopt); });
      return;
    }
    timer_.setSingleShot(true);
    timer_.setInterval(timeoutMs);
    connect(&timer_, &QTimer::timeout, this, [this] { finish(std::nullopt); });
    connect(&socket_, &QLocalSocket::connected, this, [this, line] {
      sent_ = true;
      socket_.write(line);
      socket_.flush();
    });
    connect(&socket_, &QLocalSocket::readyRead, this,
            [this] { received_ += socket_.readAll(); });
    connect(&socket_, &QLocalSocket::disconnected, this, [this] {
      received_ += socket_.readAll();
      finish(decodeReply(received_));
    });
    connect(&socket_, &QLocalSocket::errorOccurred, this,
            [this](QLocalSocket::LocalSocketError error) {
              // A normal daemon reply ends at EOF. Qt can report the peer
              // close before disconnected drains the final response bytes.
              if (error != QLocalSocket::PeerClosedError)
                finish(std::nullopt);
            });
    timer_.start();
    socket_.connectToServer(controlSocketPath(), QIODevice::ReadWrite);
  }

private:
  void finish(std::optional<QJsonObject> reply) {
    if (finished_) {
      return;
    }
    finished_ = true;
    const bool sent = sent_;
    timer_.stop();
    socket_.abort();
    auto handler = std::move(handler_);
    deleteLater();
    handler(std::move(reply), sent);
  }

  QLocalSocket socket_;
  QTimer timer_;
  QByteArray received_;
  MutationReplyHandler handler_;
  bool sent_ = false;
  bool finished_ = false;
};

QString cleanAbsolute(const QString &path) {
  return QDir::cleanPath(QFileInfo(path).absoluteFilePath());
}

} // namespace

QString controlSocketPath() {
  const auto runtime = qEnvironmentVariable(
      "XDG_RUNTIME_DIR", QStringLiteral("/run/user/%1").arg(getuid()));
  return QDir(runtime).filePath(QStringLiteral("cirrove/control.sock"));
}

QList<Mount> mountsFromStatus(const QJsonObject &status) {
  QList<Mount> result;
  const auto accounts = status.value(QStringLiteral("accounts")).toArray();
  QHash<QString, int> labels, ids, paths;
  for (const auto value : accounts) {
    const auto account = value.toObject();
    ++labels[account.value("label").toString()];
    ++ids[account.value("account_id").toString()];
    const auto mounted = account.value("mounted");
    if (!mounted.isBool())
      return {};
    if (!mounted.toBool())
      continue;
    const auto path = account.value("mount_path").toString();
    // Without a usable path we cannot exclude a nested mount.
    if (!path.startsWith('/') || path.contains(QChar::Null) ||
        QDir::cleanPath(path) != path)
      return {};
    ++paths[path];
  }
  for (const auto value : accounts) {
    const auto account = value.toObject();
    if (!account.value("mounted").toBool())
      continue;
    const auto path = account.value("mount_path").toString();
    const auto label = account.value("label").toString();
    const auto id = account.value("account_id").toString();
    const auto provider = account.value("provider").toString();
    const auto drive = account.value("drive_id").toString();
    const auto root = account.value("root_id").toString();
    // Keep an ineligible nested mount in the lookup. Dropping it would
    // redirect its paths to a shorter, otherwise valid parent mount.
    Mount mount{id, label, path};
    if (!account.value("recovery_only").toBool(true) &&
        paths.value(path) == 1 && labels.value(label) == 1 &&
        ids.value(id) == 1 && !label.trimmed().isEmpty() &&
        !id.trimmed().isEmpty() && !provider.trimmed().isEmpty() &&
        !drive.trimmed().isEmpty() && !root.trimmed().isEmpty()) {
      mount.identity = {{"label", label},       {"account", id},
                        {"provider", provider}, {"drive", drive},
                        {"root", root},         {"mount", path}};
    }
    result.push_back(mount);
  }
  return result;
}

std::optional<LocatedPath> locate(const QList<Mount> &mounts,
                                  const QString &path) {
  const auto candidate = cleanAbsolute(path);
  const Mount *best = nullptr;
  QString relative;
  for (const auto &mount : mounts) {
    const auto root = QDir::cleanPath(mount.path);
    QString current;
    if (candidate == root) {
      current = QString();
    } else if (candidate.startsWith(root + QLatin1Char('/'))) {
      current = candidate.mid(root.size() + 1);
    } else {
      continue;
    }
    if (!best || root.size() > best->path.size()) {
      best = &mount;
      relative = current;
    }
  }
  if (!best) {
    return std::nullopt;
  }
  return LocatedPath{best->label, relative, best->identity};
}

QList<PathState> statesFromReply(const QJsonObject &reply) {
  QList<PathState> result;
  if (!reply.value(QStringLiteral("refusal")).toString().isEmpty()) {
    return result;
  }
  for (const auto value : reply.value(QStringLiteral("states")).toArray()) {
    const auto state = value.toObject();
    result.push_back({state.value(QStringLiteral("path")).toString(),
                      state.value(QStringLiteral("kind")).toString(),
                      state.value(QStringLiteral("pinned")).toString(),
                      state.value(QStringLiteral("size")).toInteger(),
                      state.value(QStringLiteral("resident")).toInteger(),
                      state.value(QStringLiteral("refusal")).toString(),
                      state.value(QStringLiteral("cached_only")).toBool()});
  }
  return result;
}

QString overlayFor(const PathState &state) {
  if (!state.refusal.isEmpty() || state.pinned.isEmpty() || state.cachedOnly) {
    return {};
  }
  if (state.kind == QLatin1String("folder") || state.resident >= state.size) {
    return QStringLiteral("io.github.Dandiccf.Cirrove-kept");
  }
  return QStringLiteral("io.github.Dandiccf.Cirrove-fetching");
}

bool shouldUnpin(const QList<PathState> &states) {
  return !states.isEmpty() &&
         std::all_of(states.cbegin(), states.cend(),
                     [](const PathState &state) {
                       return state.refusal.isEmpty() &&
                              state.pinned == QLatin1String("direct");
                     });
}

QJsonObject pinBody(QJsonObject identity, const QString &relative,
                    bool recursive) {
  identity.insert(QStringLiteral("path"), relative);
  identity.insert(QStringLiteral("recursive"), recursive);
  return identity;
}

bool opensInBrowser(const QString &provider) {
  return provider == QLatin1String("icloud") || managesSharing(provider);
}

bool managesSharing(const QString &provider) {
  return provider == QLatin1String("onedrive") ||
         provider == QLatin1String("googledrive") ||
         provider == QLatin1String("nextcloud") ||
         provider == QLatin1String("dropbox") || pluginProvider(provider);
}

std::optional<QUrl> trustedBrowserUrl(const QString &raw,
                                      const QString &provider,
                                      const QString &server) {
  // Compared as text on purpose: the daemon sends a normalized address, so
  // anything QUrl would have to repair is refused instead.
  const QLatin1String https("https://");
  const auto plain = [&](const QString &value) {
    return value.size() <= 2048 && value.startsWith(https) &&
           std::all_of(value.cbegin(), value.cend(), [](QChar c) {
             return c > QLatin1Char(' ') && c < QChar(0x7f) &&
                    !QStringLiteral("\\\"<>").contains(c);
           });
  };
  if (!plain(raw)) {
    return std::nullopt;
  }
  const auto slash = raw.indexOf(QLatin1Char('/'), https.size());
  if (slash <= https.size()) {
    return std::nullopt;
  }
  const auto host = raw.mid(https.size(), slash - https.size());
  bool trusted = false;
  if (provider == QLatin1String("icloud")) {
    trusted = raw == QLatin1String("https://www.icloud.com/iclouddrive") ||
              raw == QLatin1String("https://www.icloud.com/iclouddrive/");
  } else if (pluginProvider(provider)) {
    trusted = server == raw.left(slash) && !host.contains(QLatin1Char('@'));
  } else if (provider == QLatin1String("nextcloud")) {
    auto path = raw.mid(slash + 1).toLower();
    path = path.section(QLatin1Char('?'), 0, 0).section(QLatin1Char('#'), 0, 0);
    path.replace(QLatin1String("%2e"), QLatin1String("."));
    const auto steps = path.split(QLatin1Char('/'));
    static const QRegularExpression page(QStringLiteral(
        R"(\A(?:(?:index\.php/)?f/[0-9]{1,32}|apps/files/|s/[A-Za-z0-9_-]+)\z)"));
    trusted = plain(server) && server.endsWith(QLatin1Char('/')) &&
              raw.startsWith(server) && !steps.contains(QLatin1String(".")) &&
              !steps.contains(QLatin1String("..")) &&
              !server.contains(QLatin1Char('?')) &&
              !server.contains(QLatin1Char('#')) &&
              page.match(raw.mid(server.size())).hasMatch();
  } else if (provider == QLatin1String("onedrive")) {
    trusted = host == QLatin1String("onedrive.live.com") ||
              host == QLatin1String("1drv.ms");
    for (const auto *domain :
         {".onedrive.live.com", ".sharepoint.com", ".sharepoint-df.com"}) {
      trusted |= host.endsWith(QLatin1String(domain)) &&
                 !host.startsWith(QLatin1Char('.'));
    }
  } else if (provider == QLatin1String("googledrive")) {
    trusted = host == QLatin1String("drive.google.com") ||
              host == QLatin1String("docs.google.com");
  } else if (provider == QLatin1String("dropbox")) {
    trusted = host == QLatin1String("www.dropbox.com");
  }
  const QUrl url(raw, QUrl::StrictMode);
  if (!trusted || !url.isValid() || url.scheme() != QLatin1String("https") ||
      !url.userInfo().isEmpty() || url.host().isEmpty() || url.port() == 0 ||
      url.authority() != host) {
    return std::nullopt;
  }
  return url;
}

std::optional<QUrl> trustedSharingUrl(const QString &raw,
                                      const QString &provider,
                                      const QString &server) {
  if (!managesSharing(provider)) {
    return std::nullopt;
  }
  return trustedBrowserUrl(raw, provider, server);
}

std::optional<SharingInquiry> parseSharingReply(const QJsonObject &reply,
                                                const QString &provider) {
  if (reply.contains(QStringLiteral("refusal"))) {
    return std::nullopt;
  }
  const auto server = reply.value(QStringLiteral("server")).toString();
  const auto url = trustedSharingUrl(
      reply.value(QStringLiteral("url")).toString(), provider, server);
  if (!url) {
    return std::nullopt;
  }
  SharingInquiry inquiry;
  inquiry.itemName = reply.value(QStringLiteral("item_name")).toString();
  inquiry.pageUrl = *url;
  inquiry.server = server;
  inquiry.restriction = reply.value(QStringLiteral("restriction")).toString();
  inquiry.restrictionCode =
      reply.value(QStringLiteral("restriction_code")).toString();

  if (reply.contains(QStringLiteral("native")) &&
      !reply.value(QStringLiteral("native")).isNull()) {
    if (!reply.value(QStringLiteral("native")).isObject()) {
      return std::nullopt;
    }
    const auto nativeObj = reply.value(QStringLiteral("native")).toObject();
    if (!nativeObj.value(QStringLiteral("confirmation")).isObject() ||
        !nativeObj.value(QStringLiteral("audiences")).isArray() ||
        !nativeObj.value(QStringLiteral("access_levels")).isArray() ||
        !nativeObj.value(QStringLiteral("supports_expiration")).isBool() ||
        !nativeObj.value(QStringLiteral("expiration_required")).isBool()) {
      return std::nullopt;
    }
    const auto conf =
        nativeObj.value(QStringLiteral("confirmation")).toObject();
    const auto kind = conf.value(QStringLiteral("kind")).toString();
    if (conf.value(QStringLiteral("collection")).toString().isEmpty() ||
        conf.value(QStringLiteral("item_id")).toString().isEmpty() ||
        (kind != QLatin1String("file") && kind != QLatin1String("folder") &&
         kind != QLatin1String("package"))) {
      return std::nullopt;
    }
    NativeSharingOptions native;
    native.confirmation = conf;
    for (const auto val :
         nativeObj.value(QStringLiteral("audiences")).toArray()) {
      const auto aud = val.toString();
      if (aud != QLatin1String("organization") &&
          aud != QLatin1String("anyone")) {
        return std::nullopt;
      }
      native.audiences.append(aud);
    }
    for (const auto val :
         nativeObj.value(QStringLiteral("access_levels")).toArray()) {
      const auto acc = val.toString();
      if (acc != QLatin1String("view") && acc != QLatin1String("edit")) {
        return std::nullopt;
      }
      native.accessLevels.append(acc);
    }
    if (native.audiences.isEmpty() || native.accessLevels.isEmpty()) {
      return std::nullopt;
    }
    native.supportsExpiration =
        nativeObj.value(QStringLiteral("supports_expiration")).toBool();
    native.expirationRequired =
        nativeObj.value(QStringLiteral("expiration_required")).toBool();
    if (nativeObj.contains(QStringLiteral("max_expiration_days")) &&
        !nativeObj.value(QStringLiteral("max_expiration_days")).isNull()) {
      const int maxDays =
          nativeObj.value(QStringLiteral("max_expiration_days")).toInt(-1);
      if (maxDays <= 0) {
        return std::nullopt;
      }
      native.maxExpirationDays = maxDays;
    }
    inquiry.native = std::move(native);
  }
  return inquiry;
}

std::optional<QString> validateShareExpiration(const QString &raw,
                                               bool supportsExpiration,
                                               bool required,
                                               std::optional<int> maxDays,
                                               const QDate &today,
                                               QString *normalized) {
  const auto trimmed = raw.trimmed();
  if (trimmed.isEmpty()) {
    if (normalized) {
      normalized->clear();
    }
    if (required) {
      return QStringLiteral("required");
    }
    return std::nullopt;
  }
  if (!supportsExpiration) {
    return QStringLiteral("unsupported");
  }
  if (trimmed.size() != 10 || trimmed.at(4) != QLatin1Char('-') ||
      trimmed.at(7) != QLatin1Char('-')) {
    return QStringLiteral("format");
  }
  for (int i = 0; i < 10; ++i) {
    if (i == 4 || i == 7) {
      continue;
    }
    if (!trimmed.at(i).isDigit()) {
      return QStringLiteral("format");
    }
  }
  const auto parsed = QDate::fromString(trimmed, Qt::ISODate);
  if (!parsed.isValid() || parsed.toString(Qt::ISODate) != trimmed) {
    return QStringLiteral("invalid_date");
  }
  const auto daysAhead = today.daysTo(parsed);
  if (daysAhead < 1) {
    return QStringLiteral("past_or_today");
  }
  if (maxDays && daysAhead > *maxDays) {
    return QStringLiteral("exceeds_max");
  }
  if (normalized) {
    *normalized = trimmed;
  }
  return std::nullopt;
}

QJsonObject createShareLinkBody(const QJsonObject &selection,
                                const QString &relative,
                                const QJsonObject &confirmation,
                                const QString &audience,
                                const QString &access,
                                const QString &expiresOn) {
  QJsonObject body{{QStringLiteral("selection"), selection},
                   {QStringLiteral("path"), relative},
                   {QStringLiteral("confirmation"), confirmation},
                   {QStringLiteral("audience"), audience},
                   {QStringLiteral("access"), access}};
  if (!expiresOn.isEmpty()) {
    body.insert(QStringLiteral("expires_on"), expiresOn);
  }
  return body;
}

bool controlRequestFits(const QString &verb, const QJsonObject &body) {
  return requestLine(verb, body).size() <= MaxControlRequestBytes;
}

bool supportsCapability(const QJsonObject &capabilitiesReply,
                        const QString &name, int minVersion) {
  const auto capsVal =
      capabilitiesReply.value(QStringLiteral("capabilities"));
  if (!capsVal.isObject()) {
    return false;
  }
  const auto val = capsVal.toObject().value(name);
  if (val.isBool() || !val.isDouble()) {
    return false;
  }
  const double raw = val.toDouble(-1.0);
  const int intVal = static_cast<int>(raw);
  return static_cast<double>(intVal) == raw && intVal >= minVersion;
}

std::optional<QUrl> verifyCreatedShareReply(const QJsonObject &reply,
                                            const QString &provider,
                                            const QString &pinnedServer) {
  if (reply.contains(QStringLiteral("refusal"))) {
    return std::nullopt;
  }
  const auto replyServer = reply.value(QStringLiteral("server")).toString();
  if (replyServer != pinnedServer) {
    return std::nullopt;
  }
  const auto url = trustedSharingUrl(
      reply.value(QStringLiteral("url")).toString(), provider, pinnedServer);
  if (url && provider == QLatin1String("dropbox")) {
    static const QRegularExpression route(QStringLiteral("^/(scl|s|sh)/[^/]+"));
    if (!route.match(url->path(QUrl::FullyEncoded)).hasMatch()) {
      return std::nullopt;
    }
  }
  return url;
}

std::optional<QJsonObject> requestSync(const QString &verb,
                                       const QJsonObject &body, int timeoutMs) {
  const auto line = requestLine(verb, body);
  if (line.size() > MaxControlRequestBytes) {
    return std::nullopt;
  }
  QLocalSocket socket;
  socket.connectToServer(controlSocketPath(), QIODevice::ReadWrite);
  if (!socket.waitForConnected(timeoutMs)) {
    return std::nullopt;
  }
  if (socket.write(line) != line.size() ||
      !socket.waitForBytesWritten(timeoutMs)) {
    return std::nullopt;
  }
  QByteArray received;
  QTimer deadline;
  deadline.setSingleShot(true);
  deadline.start(timeoutMs);
  while (deadline.remainingTime() > 0) {
    if (socket.bytesAvailable() == 0 &&
        !socket.waitForReadyRead(std::max(1, deadline.remainingTime()))) {
      if (socket.state() == QLocalSocket::UnconnectedState) {
        break;
      }
      continue;
    }
    received += socket.readAll();
  }
  received += socket.readAll();
  return decodeReply(received);
}

void requestAsync(QObject *owner, const QString &verb, const QJsonObject &body,
                  ReplyHandler handler, int timeoutMs) {
  requestMutationAsync(
      owner, verb, body,
      [handler = std::move(handler)](std::optional<QJsonObject> reply, bool) {
        handler(std::move(reply));
      },
      timeoutMs);
}

void requestMutationAsync(QObject *owner, const QString &verb,
                          const QJsonObject &body, MutationReplyHandler handler,
                          int timeoutMs) {
  new AsyncRequest(owner, verb, body, std::move(handler), timeoutMs);
}

} // namespace CirroveDolphin
