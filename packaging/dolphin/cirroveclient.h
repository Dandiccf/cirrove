#pragma once

#include <QDate>
#include <QJsonObject>
#include <QList>
#include <QObject>
#include <QString>
#include <QStringList>
#include <QUrl>
#include <functional>
#include <optional>

namespace CirroveDolphin {

struct Mount {
  QString accountId;
  QString label;
  QString path;
  // Empty for subscription-only mounts and ineligible status entries.
  QJsonObject identity{};
};

struct LocatedPath {
  QString label;
  QString relative;
  QJsonObject identity;
};

struct PathState {
  QString path;
  QString kind;
  QString pinned;
  qint64 size = 0;
  qint64 resident = 0;
  QString refusal;
  bool cachedOnly = false;
};

QString controlSocketPath();
QList<Mount> mountsFromStatus(const QJsonObject &status);
std::optional<LocatedPath> locate(const QList<Mount> &mounts,
                                  const QString &path);
QList<PathState> statesFromReply(const QJsonObject &reply);
QString overlayFor(const PathState &state);
bool shouldUnpin(const QList<PathState> &states);
QJsonObject pinBody(QJsonObject identity, const QString &relative,
                    bool recursive);

bool opensInBrowser(const QString &provider);
bool managesSharing(const QString &provider);
// Repeats the daemon's origin check before anything reaches a browser. `server`
// is the configured Nextcloud base or verified plugin origin from the reply.
std::optional<QUrl> trustedBrowserUrl(const QString &raw,
                                      const QString &provider,
                                      const QString &server);
std::optional<QUrl> trustedSharingUrl(const QString &raw,
                                      const QString &provider,
                                      const QString &server);

struct NativeSharingOptions {
  QJsonObject confirmation;
  QStringList audiences;
  QStringList accessLevels;
  bool supportsExpiration = false;
  bool expirationRequired = false;
  std::optional<int> maxExpirationDays{};
};

struct SharingInquiry {
  QString itemName;
  QUrl pageUrl;
  QString server;
  std::optional<NativeSharingOptions> native{};
  QString restriction;
  QString restrictionCode;
};

std::optional<SharingInquiry> parseSharingReply(const QJsonObject &reply,
                                                const QString &provider);
std::optional<QString> validateShareExpiration(const QString &raw,
                                               bool supportsExpiration,
                                               bool required,
                                               std::optional<int> maxDays,
                                               const QDate &today,
                                               QString *normalized = nullptr);
QJsonObject createShareLinkBody(const QJsonObject &selection,
                                const QString &relative,
                                const QJsonObject &confirmation,
                                const QString &audience,
                                const QString &access,
                                const QString &expiresOn);
bool controlRequestFits(const QString &verb, const QJsonObject &body);
bool supportsCapability(const QJsonObject &capabilitiesReply,
                        const QString &name, int minVersion = 1);
std::optional<QUrl> verifyCreatedShareReply(const QJsonObject &reply,
                                            const QString &provider,
                                            const QString &pinnedServer);

std::optional<QJsonObject> requestSync(const QString &verb,
                                       const QJsonObject &body = {},
                                       int timeoutMs = 500);

using ReplyHandler = std::function<void(std::optional<QJsonObject>)>;
using MutationReplyHandler =
    std::function<void(std::optional<QJsonObject>, bool sent)>;
void requestAsync(QObject *owner, const QString &verb, const QJsonObject &body,
                  ReplyHandler handler, int timeoutMs = 3000);
void requestMutationAsync(QObject *owner, const QString &verb,
                          const QJsonObject &body, MutationReplyHandler handler,
                          int timeoutMs = 3000);

} // namespace CirroveDolphin
