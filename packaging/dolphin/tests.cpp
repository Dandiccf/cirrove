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
           Address{"icloud", "https://www.icloud.com/iclouddrive", "", true},
           Address{"ext.acme.cloud", "https://cloud.test:8443/a",
                   "https://cloud.test:8443", true},
           Address{"ext.acme.cloud", "https://cloud.test:8443/a",
                   "https://cloud.test", false},
           Address{"ext.acme.cloud", "https://cloud.test/a", "", false},
           Address{"ext.acme.cloud", "https://@cloud.test/a",
                   "https://@cloud.test", false},
           Address{"ext.acme-", "https://cloud.test/a", "https://cloud.test",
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

  const auto base = QStringLiteral("https://cloud.example.test/nc/");
  const auto nextcloud = QStringLiteral("nextcloud");
  for (auto check : {trustedBrowserUrl, trustedSharingUrl}) {
    require(check(base + QStringLiteral("apps/files/"), nextcloud, base)
                .has_value(),
            "Nextcloud Files root");
    for (const auto &route :
         {QStringLiteral("index.php/f/"), QStringLiteral("f/")}) {
      require(check(base + route + QStringLiteral("42"), nextcloud, base)
                  .has_value(),
              "Nextcloud file page");
      for (const auto *suffix :
           {"", "abc", "%34", "42/extra", "42?download", "42#section"}) {
        const auto address = base + route + QLatin1String(suffix);
        require(!check(address, nextcloud, base), qPrintable(address));
      }
    }
  }

  require(
      !trustedSharingUrl(QStringLiteral("https://www.icloud.com/iclouddrive"),
                         QStringLiteral("icloud"), {}),
      "iCloud is browser only");
  const auto origin = QStringLiteral("https://cloud.test:8443");
  const auto plugin = QStringLiteral("ext.acme.cloud");
  const QJsonObject created{{"server", origin}, {"url", origin + "/s/key"}};
  require(verifyCreatedShareReply(created, plugin, origin).has_value() &&
              !verifyCreatedShareReply(created, plugin,
                                       QStringLiteral("https://cloud.test")),
          "plugin links must match the pinned origin");
  require(
      verifyCreatedShareReply({{"url", "https://www.dropbox.com/scl/fi/key"}},
                              QStringLiteral("dropbox"), {})
              .has_value() &&
          !verifyCreatedShareReply({{"url", "https://www.dropbox.com/home"}},
                                   QStringLiteral("dropbox"), {}),
      "Dropbox creation requires a link route");

  require(trustedSharingUrl(QStringLiteral("https://1drv.ms/w/s!Share123"),
                            QStringLiteral("onedrive"), {})
              .has_value(),
          "1drv.ms sharing link must pass trustedSharingUrl");
  require(trustedSharingUrl(
              QStringLiteral("https://cloud.example.test/base/s/Tok1"),
              QStringLiteral("nextcloud"),
              QStringLiteral("https://cloud.example.test/base/"))
              .has_value(),
          "Nextcloud /s/ sharing link must pass trustedSharingUrl");
  require(!trustedSharingUrl(
              QStringLiteral("https://attacker.example.test/s/Tok1"),
              QStringLiteral("onedrive"), {})
               .has_value(),
          "untrusted sharing link must be rejected");

  const QDate today(2026, 12, 29);
  QString normalized;
  require(!validateShareExpiration(QStringLiteral("2027-01-05"), true, true, 14,
                                   today, &normalized)
               .has_value() &&
              normalized == QLatin1String("2027-01-05"),
          "valid future expiration within maxDays must pass");
  require(validateShareExpiration(QStringLiteral("2026-12-29"), true, false,
                                  std::nullopt, today)
              .has_value(),
          "today must be rejected as expiration date");
  require(validateShareExpiration(QStringLiteral("2027-01-20"), true, true, 14,
                                  today)
              .has_value(),
          "expiration past maxDays must be rejected");

  const auto parsed = parseSharingReply(
      QJsonObject{
          {QStringLiteral("item_name"), QStringLiteral("Report.docx")},
          {QStringLiteral("url"),
           QStringLiteral("https://contoso.sharepoint.com/Report.docx")},
          {QStringLiteral("native"),
           QJsonObject{
               {QStringLiteral("confirmation"),
                QJsonObject{{QStringLiteral("collection"), QStringLiteral("d")},
                            {QStringLiteral("item_id"), QStringLiteral("i1")},
                            {QStringLiteral("revision"), QStringLiteral("v1")},
                            {QStringLiteral("kind"), QStringLiteral("file")}}},
               {QStringLiteral("audiences"),
                QJsonArray{QStringLiteral("organization"),
                           QStringLiteral("anyone")}},
               {QStringLiteral("access_levels"),
                QJsonArray{QStringLiteral("view"), QStringLiteral("edit")}},
               {QStringLiteral("supports_expiration"), true},
               {QStringLiteral("expiration_required"), false}}}},
      QStringLiteral("onedrive"));
  require(parsed && parsed->native &&
              parsed->native->audiences.size() == 2 &&
              parsed->itemName == QLatin1String("Report.docx"),
          "valid item-sharing reply must parse native options");

  require(controlRequestFits(QStringLiteral("item-sharing"),
                             QJsonObject{{QStringLiteral("path"),
                                          QStringLiteral("Report.docx")}}),
          "ordinary sharing request must fit 8192-byte limit");
  require(!controlRequestFits(
              QStringLiteral("item-sharing"),
              QJsonObject{{QStringLiteral("path"), QString(8200, QLatin1Char('a'))}}),
          "oversized sharing request (>8192 bytes) must be rejected pre-socket");

  require(!verifyCreatedShareReply(
               QJsonObject{
                   {QStringLiteral("url"),
                    QStringLiteral("https://evil.example.test/base/s/Tok1")},
                   {QStringLiteral("server"),
                    QStringLiteral("https://evil.example.test/base/")}},
               QStringLiteral("nextcloud"),
               QStringLiteral("https://cloud.example.test/base/"))
               .has_value(),
          "swapped server origin in create-share-link reply must be rejected");
  require(!verifyCreatedShareReply(
               QJsonObject{
                   {QStringLiteral("url"),
                    QStringLiteral("https://1drv.ms/w/s!Share123")},
                   {QStringLiteral("server"),
                    QStringLiteral("https://evil.example.test/")}},
               QStringLiteral("onedrive"), QString())
               .has_value(),
          "unexpected server field on non-Nextcloud reply must be rejected");

  require(supportsCapability(
              QJsonObject{{QStringLiteral("capabilities"),
                           QJsonObject{{QStringLiteral("create-share-link"), 1}}}},
              QStringLiteral("create-share-link")),
          "create-share-link capability v1 must be accepted");
  require(supportsCapability(
              QJsonObject{{QStringLiteral("capabilities"),
                           QJsonObject{{QStringLiteral("create-share-link"), 2}}}},
              QStringLiteral("create-share-link")),
          "higher create-share-link capability version must be accepted");
  require(!supportsCapability(
               QJsonObject{{QStringLiteral("capabilities"),
                            QJsonObject{{QStringLiteral("create-share-link"), 0}}}},
               QStringLiteral("create-share-link")),
          "version 0 capability must be rejected");
  require(!supportsCapability(
               QJsonObject{{QStringLiteral("capabilities"),
                            QJsonObject{{QStringLiteral("create-share-link"), true}}}},
               QStringLiteral("create-share-link")),
          "boolean capability value must be rejected");
  require(!supportsCapability(
               QJsonObject{{QStringLiteral("capabilities"),
                            QJsonObject{{QStringLiteral("item-sharing"), 1}}}},
               QStringLiteral("create-share-link")),
          "missing create-share-link capability must be rejected");
  return 0;
}
