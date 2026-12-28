#include "cirroveclient.h"

#include <QJsonArray>
#include <QJsonObject>
#include <cstdlib>
#include <iostream>

using namespace CirroveDolphin;

namespace {
void require(bool condition, const char *message) {
  if (!condition) {
    std::cerr << message << '\n';
    std::exit(1);
  }
}
} // namespace

int main() {
  const QJsonObject status{
      {QStringLiteral("accounts"),
       QJsonArray{
           QJsonObject{
               {QStringLiteral("account_id"), QStringLiteral("one")},
               {QStringLiteral("label"), QStringLiteral("Personal")},
               {QStringLiteral("mounted"), true},
               {QStringLiteral("mount_path"), QStringLiteral("/cloud")}},
           QJsonObject{
               {QStringLiteral("account_id"), QStringLiteral("two")},
               {QStringLiteral("label"), QStringLiteral("Nested")},
               {QStringLiteral("mounted"), true},
               {QStringLiteral("mount_path"), QStringLiteral("/cloud/team")}},
           QJsonObject{{QStringLiteral("label"), QStringLiteral("Off")},
                       {QStringLiteral("mounted"), false},
                       {QStringLiteral("mount_path"), QStringLiteral("/off")}},
       }}};
  const auto mounts = mountsFromStatus(status);
  require(mounts.size() == 2, "only mounted accounts are eligible");
  const auto nested = locate(mounts, QStringLiteral("/cloud/team/a.txt"));
  require(nested && nested->label == QLatin1String("Nested") &&
              nested->relative == QLatin1String("a.txt"),
          "the longest mount must win");
  require(!locate(mounts, QStringLiteral("/cloudy/a.txt")),
          "a textual prefix is not a path below the mount");
  const auto root = locate(mounts, QStringLiteral("/cloud"));
  require(root && root->relative.isEmpty(),
          "the mount root has an empty relative path");

  PathState fetched{QStringLiteral("a"),
                    QStringLiteral("file"),
                    QStringLiteral("direct"),
                    10,
                    10,
                    {}};
  PathState fetching{QStringLiteral("b"),
                     QStringLiteral("file"),
                     QStringLiteral("direct"),
                     10,
                     4,
                     {}};
  PathState onDemand{
      QStringLiteral("c"), QStringLiteral("file"), {}, 10, 10, {}};
  require(overlayFor(fetched).endsWith(QLatin1String("-kept")),
          "a resident pin gets the kept badge");
  const auto cached = statesFromReply(
      {{"states", QJsonArray{QJsonObject{{"path", "report"}, {"kind", "file"},
                                        {"pinned", "direct"}, {"size", 10},
                                        {"resident", 10}, {"cached_only", true}}}}});
  require(cached.size() == 1 && overlayFor(cached.first()).isEmpty(),
          "a cached replacement is not protected by an older pin");
  require(shouldUnpin(cached), "the original pin can still be released");
  require(overlayFor(fetching).endsWith(QLatin1String("-fetching")),
          "an incomplete pin gets the fetching badge");
  require(overlayFor(onDemand).isEmpty(),
          "ordinary on-demand files get no badge");
  require(shouldUnpin({fetched, fetching}), "all direct pins offer unpin");
  require(!shouldUnpin({fetched, onDemand}),
          "a mixed selection never removes a pin");

  const auto body = pinBody({{"label", "Drive"}, {"account", "two"}},
                            QStringLiteral("folder"), true);
  require(body.value(QStringLiteral("label")) == QLatin1String("Drive") &&
              body.value("account") == QLatin1String("two") &&
              body.value(QStringLiteral("path")) == QLatin1String("folder") &&
              body.value(QStringLiteral("recursive")).toBool(),
          "folder actions preserve account, path and recursion");

  struct Address {
    const char *provider;
    const char *url;
    const char *server;
    bool trusted;
  };
  for (const auto &item : {
           Address{"onedrive", "https://contoso.sharepoint.com/a%20b?web=1", "",
                   true},
           Address{"onedrive", "https://1drv.ms/f/a", "", true},
           Address{"googledrive", "https://drive.google.com/open?id=a", "",
                   true},
           Address{"dropbox", "https://www.dropbox.com/home/a", "", true},
           Address{"nextcloud", "https://localhost:8443/base/f/42",
                   "https://localhost:8443/base/", true},
           Address{"onedrive", "", "", false},
           Address{"onedrive", "http://contoso.sharepoint.com/a", "", false},
           Address{"onedrive", "https://u@contoso.sharepoint.com/a", "", false},
           Address{"onedrive", "https://contoso.sharepoint.com:8443/a", "",
                   false},
           Address{"onedrive", "https://a.test/contoso.sharepoint.com/", "",
                   false},
           Address{"onedrive", "https://a.test?.sharepoint.com/a", "", false},
           Address{"onedrive", "https://a.test\\.sharepoint.com/a", "", false},
           Address{"onedrive", "https://.sharepoint.com/a", "", false},
           Address{"onedrive", "https://contoso.sharepoint.com/a b", "", false},
           Address{"onedrive", "file:///etc/passwd", "", false},
           Address{"googledrive", "https://contoso.sharepoint.com/a", "",
                   false},
           Address{"icloud", "https://www.icloud.com/a", "", false},
           Address{"nextcloud", "https://a.test/f/42", "", false},
           Address{"nextcloud", "https://a.test/based/f/42",
                   "https://a.test/base/", false},
           Address{"nextcloud", "https://a.test/base/%2E./f/42",
                   "https://a.test/base/", false},
           Address{"nextcloud", "https://a.test/base.evil/",
                   "https://a.test/base", false},
       }) {
    const auto found = trustedBrowserUrl(QString::fromLatin1(item.url),
                                         QString::fromLatin1(item.provider),
                                         QString::fromLatin1(item.server));
    require(found.has_value() == item.trusted, item.url);
    require(!found || found->toEncoded() == item.url,
            "the browser must get exactly the checked address");
  }
  return 0;
}
