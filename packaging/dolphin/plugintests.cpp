#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KOverlayIconPlugin>
#include <KPluginFactory>
#include <KPluginMetaData>
#include <QAction>
#include <QApplication>
#include <QDesktopServices>
#include <QDir>
#include <QEventLoop>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalServer>
#include <QLocalSocket>
#include <QPluginLoader>
#include <QSemaphore>
#include <QTemporaryDir>
#include <QThread>
#include <QTimer>
#include <QWidget>
#include <cstdlib>
#include <functional>
#include <iostream>
#include <memory>
#include <sys/stat.h>

// Stands in for the browser, so that no test ever starts one.
class Browser final : public QObject {
  Q_OBJECT
public:
  QList<QUrl> opened;
public Q_SLOTS:
  void open(const QUrl &url) { opened.append(url); }
};

namespace {
void require(bool condition, const char *message) {
  if (!condition) {
    std::cerr << message << '\n';
    std::exit(1);
  }
}
// Answer the plugin through a private socket until the returned thread stops.
QThread *serve(QList<QByteArray> &requests,
               std::function<QJsonObject(const QByteArray &)> answer) {
  const auto endpoint =
      qEnvironmentVariable("XDG_RUNTIME_DIR") + "/cirrove/control.sock";
  auto ready = std::make_shared<QSemaphore>();
  auto *server = QThread::create([&requests, answer, endpoint, ready] {
    QLocalServer listener;
    require(listener.listen(endpoint), "cannot start synthetic service");
    ready->release();
    while (!QThread::currentThread()->isInterruptionRequested()) {
      if (!listener.waitForNewConnection(20))
        continue;
      auto *client = listener.nextPendingConnection();
      require(client &&
                  (client->canReadLine() || client->waitForReadyRead(1000)),
              "missing plugin request");
      const auto line = client->readLine().trimmed();
      requests.append(line);
      client->write(QJsonDocument(answer(line)).toJson(QJsonDocument::Compact));
      require(client->waitForBytesWritten(1000),
              "failed to send synthetic response");
      client->disconnectFromServer();
    }
  });
  server->start();
  require(ready->tryAcquire(1, 2000), "synthetic service did not start");
  return server;
}

void stopServing(QThread *server) {
  server->requestInterruption();
  require(server->wait(2000), "synthetic service did not stop");
  delete server;
}

// Exercise the loaded action through a private socket. A refusal must end
// the request, even if a daemon does not understand the selected-mount verb.
void checkAction(KAbstractFileItemActionPlugin *plugin,
                 const QJsonArray &accounts, bool direct,
                 const QJsonObject &expected = {},
                 const QStringList &paths = {"/cloud/team/item"},
                 bool cachedOnly = false, bool stop = false) {
  QList<QByteArray> requests;
  auto *server = serve(requests, [&](const QByteArray &line) -> QJsonObject {
    if (line == "status")
      return {{"accounts", accounts}};
    if (line == "capabilities")
      return {{"capabilities", QJsonObject{{"paths-selected", 1}}}};
    if (!line.startsWith("paths-selected "))
      return {{"refusal", "unsupported"}};
    const QJsonObject state{{"path", "item"},
                            {"cached_only", cachedOnly},
                            {"kind", direct ? "file" : "folder"},
                            {"pinned", direct ? "direct" : ""}};
    return {{"states", QJsonArray{state}}};
  });
  QWidget parent;
  KFileItemList items;
  for (const auto &path : paths) {
    items.append(KFileItem(QUrl::fromLocalFile(path),
                           direct ? "text/plain" : "inode/directory",
                           direct ? S_IFREG : S_IFDIR));
  }
  const auto actions = plugin->actions(KFileItemListProperties(items), &parent);
  if (!expected.isEmpty()) {
    require(actions.size() == (cachedOnly ? 2 : 1), "wrong offline actions");
    QEventLoop loop;
    bool refused = false;
    QObject::connect(plugin, &KAbstractFileItemActionPlugin::error, &loop,
                     [&](const QString &) {
                       refused = true;
                       loop.quit();
                     });
    QTimer::singleShot(2000, &loop, &QEventLoop::quit);
    actions.at(stop ? 1 : 0)->trigger();
    if (!refused)
      loop.exec();
    require(refused, "the selected request refusal must be surfaced");
  }
  stopServing(server);
  if (expected.isEmpty()) {
    require(actions.isEmpty() && requests.size() == 1,
            "unsafe mount must not offer actions or query paths");
    return;
  }
  // Only a provider with a web page costs the capability question.
  require(requests.removeAll("capabilities") ==
              (expected["provider"] == "icloud" ? 0 : 1),
          "one local capability question for a supported item");
  require(requests.size() == 3 && requests[0] == "status" &&
              requests[1].startsWith("paths-selected "),
          "exactly one mutation, without fallback");
  auto selection = expected;
  selection.remove("path");
  selection.remove("recursive");
  const QJsonObject lookup{{"selection", selection},
                           {"paths", QJsonArray{"item"}}};
  require(QJsonDocument::fromJson(
              requests[1].mid(QByteArray("paths-selected ").size()))
                  .object() == lookup,
          "path lookup must use the selected mount");
  const auto verb = direct && (!cachedOnly || stop)
                        ? QByteArray("unpin-selected ")
                        : QByteArray("pin-selected ");
  require(requests[2].startsWith(verb),
          "offline action must use the selected-mount verb");
  require(
      QJsonDocument::fromJson(requests[2].mid(verb.size())).object() ==
          expected,
      "offline action must send the original full identity and relative path");
}

void checkSelection(KAbstractFileItemActionPlugin *plugin) {
  QJsonObject account{{"label", "Team"},        {"account_id", "two"},
                      {"provider", "onedrive"}, {"drive_id", "drive"},
                      {"root_id", "root"},      {"mount_path", "/cloud/team"},
                      {"mounted", true},        {"recovery_only", false}};
  auto parent = account;
  parent["label"] = "Parent";
  parent["account_id"] = "one";
  parent["mount_path"] = "/cloud";
  checkAction(plugin, {account, account}, false);
  for (bool stop : {false, true}) {
    checkAction(plugin, {parent, account}, true,
                {{"label", "Team"},
                 {"account", "two"},
                 {"provider", "onedrive"},
                 {"drive", "drive"},
                 {"root", "root"},
                 {"mount", "/cloud/team"},
                 {"path", "item"},
                 {"recursive", false}},
                {"/cloud/team/item"}, true, stop);
  }
  for (const auto *provider :
       {"onedrive", "googledrive", "dropbox", "nextcloud", "icloud"}) {
    account["provider"] = provider;
    for (bool direct : {false, true}) {
      checkAction(plugin, {parent, account}, direct,
                  {{"label", "Team"},
                   {"account", "two"},
                   {"provider", provider},
                   {"drive", "drive"},
                   {"root", "root"},
                   {"mount", "/cloud/team"},
                   {"path", "item"},
                   {"recursive", !direct}});
    }
  }
  for (const auto *field :
       {"label", "account_id", "provider", "drive_id", "root_id",
        "recovery_only", "mount_path", "mounted"}) {
    auto incomplete = account;
    incomplete.remove(field);
    checkAction(plugin, {parent, incomplete}, false);
    incomplete[field] = " ";
    checkAction(plugin, {parent, incomplete}, false);
  }
  for (const auto *field : {"mount_path", "label", "account_id"}) {
    auto ambiguous = parent;
    ambiguous[field] = account.value(field);
    checkAction(plugin, {account, ambiguous}, false);
  }
  checkAction(plugin, {parent, account}, false, {},
              {"/cloud/item", "/cloud/team/item"});
  checkAction(plugin, {parent, account}, false, {}, {"/cloud/team"});
  account["recovery_only"] = true;
  checkAction(plugin, {parent, account}, false);
}
void checkBrowser(KAbstractFileItemActionPlugin *plugin) {
  Browser browser;
  QDesktopServices::setUrlHandler("https", &browser, "open");
  QJsonObject account{{"label", "Team"},        {"account_id", "two"},
                      {"provider", "onedrive"}, {"drive_id", "drive"},
                      {"root_id", "root"},      {"mount_path", "/cloud/team"},
                      {"mounted", true},        {"recovery_only", false}};
  const QString name = QString::fromUtf8("Q1 \xc3\xbc%20.docx");
  const QString page = "https://contoso.sharepoint.com/a%20b";
  struct Case {
    const char *provider;
    int capability;
    QStringList names;
    QJsonObject reply;
    int actions;
    QString failure;
  };
  const QString failed = "could not open this item";
  const QJsonObject good{{"url", page}};
  for (const auto &test : {
           Case{"onedrive", 1, {name}, good, 1, {}},
           Case{"onedrive",
                1,
                {name},
                {{"refusal", "private detail"}, {"code", "pending_upload"}},
                1,
                "not been uploaded"},
           Case{"onedrive",
                1,
                {name},
                {{"refusal", "private detail"}, {"code", "not_found"}},
                1,
                failed},
           Case{"onedrive",
                1,
                {name},
                {{"url", page}, {"refusal", "private detail"}},
                1,
                failed},
           Case{"onedrive",
                1,
                {name},
                {{"url", "https://attacker.example.test/"}},
                1,
                failed},
           Case{"googledrive", 1, {name}, good, 1, failed},
           Case{"nextcloud",
                1,
                {name},
                {{"url", "https://cloud.example.test/f/42"},
                 {"server", "https://cloud.example.test/"}},
                1,
                {}},
           Case{"onedrive", 0, {name}, good, 0, {}},
           Case{"icloud", 1, {name}, good, 0, {}},
           Case{"onedrive", 1, {name, "other"}, good, 0, {}},
       }) {
    account["provider"] = test.provider;
    browser.opened.clear();
    QList<QByteArray> requests;
    auto *server = serve(requests, [&](const QByteArray &line) -> QJsonObject {
      if (line == "status")
        return {{"accounts", QJsonArray{account}}};
      if (line == "capabilities")
        return {
            {"capabilities", QJsonObject{{"item-web-url", test.capability}}}};
      if (line.startsWith("item-web-url "))
        return test.reply;
      // Not indexed yet: no offline action, but the reason is one click away.
      return {{"refusal", "unknown path"}};
    });
    QWidget parent;
    KFileItemList items;
    for (const auto &item : test.names)
      items.append(KFileItem(QUrl::fromLocalFile("/cloud/team/" + item),
                             "text/plain", S_IFREG));
    const auto actions =
        plugin->actions(KFileItemListProperties(items), &parent);
    require(actions.size() == test.actions, "wrong browser actions");
    if (!test.actions) {
      stopServing(server);
      continue;
    }
    require(actions.first()->text().remove('&') == "Open in Browser",
            "the browser action is missing");
    QEventLoop loop;
    QString message;
    QObject::connect(plugin, &KAbstractFileItemActionPlugin::error, &loop,
                     [&](const QString &text) { message = text; });
    QTimer poll;
    QObject::connect(&poll, &QTimer::timeout, &loop, [&] {
      if (!message.isEmpty() || !browser.opened.isEmpty())
        loop.quit();
    });
    poll.start(5);
    QTimer::singleShot(2000, &loop, &QEventLoop::quit);
    actions.first()->trigger();
    loop.exec();
    stopServing(server);
    const QByteArray verb("item-web-url ");
    require(requests.last().startsWith(verb),
            "the item page was not asked for");
    const QJsonObject body{
        {"path", name},
        {"selection", QJsonObject{{"label", "Team"},
                                  {"account", "two"},
                                  {"provider", test.provider},
                                  {"drive", "drive"},
                                  {"root", "root"},
                                  {"mount", "/cloud/team"}}}};
    require(
        QJsonDocument::fromJson(requests.last().mid(verb.size())).object() ==
            body,
        "the page request must name the selected mount and item");
    if (test.failure.isEmpty()) {
      require(message.isEmpty() && browser.opened.size() == 1 &&
                  browser.opened.first().toString(QUrl::FullyEncoded) ==
                      test.reply["url"].toString(),
              "the verified page was not opened");
    } else {
      require(browser.opened.isEmpty() && message.contains(test.failure),
              "a refusal must be reported and open nothing");
    }
  }
  QDesktopServices::unsetUrlHandler("https");
}

void checkOverlay(QPluginLoader &loader) {
  QLocalServer listener;
  require(listener.listen(qEnvironmentVariable("XDG_RUNTIME_DIR") +
                          "/cirrove/control.sock"),
          "private overlay socket unavailable");
  const QUrl url = QUrl::fromLocalFile("/cloud/team/item");
  QLocalSocket *stream = nullptr;
  QLocalSocket *delayed = nullptr;
  int phase = 0;
  bool shown = false;
  QEventLoop loop;
  QObject::connect(&listener, &QLocalServer::newConnection, &loop, [&] {
    auto *client = listener.nextPendingConnection();
    QObject::connect(client, &QLocalSocket::readyRead, &loop, [&, client] {
      if (!client->canReadLine())
        return;
      const auto line = client->readLine().trimmed();
      if (line == "subscribe") {
        stream = client;
        stream->write("{\"event\":\"ready\"}\n");
        return;
      }
      const auto id = phase == 0 ? "first" : "second";
      QJsonObject reply;
      if (line == "status") {
        const QJsonObject mount{{"account_id", id},
                                {"label", "Team"},
                                {"mount_path", "/cloud/team"},
                                {"provider", "onedrive"},
                                {"mounted", true},
                                {"recovery_only", false},
                                {"drive_id", "drive"},
                                {"root_id", "root"}};
        reply = {{"accounts", QJsonArray{mount}}};
      } else {
        const QByteArray verb("paths-selected ");
        require(line.startsWith(verb), "overlay must use selected paths");
        const auto body =
            QJsonDocument::fromJson(line.mid(verb.size())).object();
        require(body["selection"].toObject()["account"] == id &&
                    body["paths"].toArray() == QJsonArray{"item"},
                "overlay used wrong account or relative path");
        if (phase == 0) {
          delayed = client;
          phase = 1;
          stream->write(
              "{\"event\":\"mount\",\"account_id\":\"second\",\"mounted\":true,"
              "\"label\":\"Team\",\"mount_path\":\"/cloud/team\"}\n");
          return;
        }
        phase = 2;
        reply = {{"states", QJsonArray{QJsonObject{{"path", "item"},
                                                   {"kind", "file"},
                                                   {"pinned", "direct"},
                                                   {"size", 5},
                                                   {"resident", 0}}}}};
      }
      client->write(QJsonDocument(reply).toJson(QJsonDocument::Compact));
      client->disconnectFromServer();
      if (delayed && phase == 1) {
        delayed->write(
            R"({"states":[{"path":"item","kind":"file","pinned":"direct","size":5,"resident":5}]})");
        delayed->disconnectFromServer();
        delayed = nullptr;
      }
    });
  });
  auto *overlay = qobject_cast<KOverlayIconPlugin *>(loader.instance());
  require(overlay, "the overlay module does not export KOverlayIconPlugin");
  QObject::connect(
      overlay, &KOverlayIconPlugin::overlaysChanged, &loop,
      [&](const QUrl &path, const QStringList &icons) {
        if (icons.isEmpty())
          return;
        require(path == url && phase == 2 &&
                    icons == QStringList{"io.github.Dandiccf.Cirrove-fetching"},
                "stale overlay reached the selected file");
        shown = true;
        loop.quit();
      });
  overlay->getOverlays(url);
  QTimer::singleShot(3000, &loop, &QEventLoop::quit);
  loop.exec();
  require(shown, "selected mount overlay did not arrive");
}

} // namespace

int main(int argc, char **argv) {
  QTemporaryDir runtime(QDir::tempPath() + "/d-XXXXXX");
  require(runtime.isValid() && QDir(runtime.path()).mkdir("cirrove"),
          "private runtime directory required");
  qputenv("XDG_RUNTIME_DIR", runtime.path().toUtf8());
  qputenv("QT_QPA_PLATFORM", "offscreen");
  // An installed Cirrove catalogue must not translate the expected strings.
  qputenv("LANGUAGE", "en");
  QApplication application(argc, argv);
  require(argc == 3, "expected the action and overlay plugin paths");

  QPluginLoader actionLoader(QString::fromLocal8Bit(argv[1]));
  KPluginMetaData actionMetadata(actionLoader);
  require(actionMetadata.isValid(),
          "the action plugin has no valid KDE metadata");
  require(actionMetadata.pluginId() == QLatin1String("cirrovefileitemaction"),
          "the action plugin id changed");
  require(
      actionMetadata.supportsMimeType(QStringLiteral("text/plain")) &&
          actionMetadata.supportsMimeType(QStringLiteral("image/png")) &&
          actionMetadata.supportsMimeType(QStringLiteral("inode/directory")),
      "the action is not discoverable for ordinary files and folders");
  require(qobject_cast<KPluginFactory *>(actionLoader.instance()),
          "the action module does not export a KPluginFactory");

  auto *plugin = qobject_cast<KPluginFactory *>(actionLoader.instance())
                     ->create<KAbstractFileItemActionPlugin>(&application);
  require(plugin, "cannot instantiate the file action");
  checkSelection(plugin);
  checkBrowser(plugin);

  QPluginLoader overlayLoader(QString::fromLocal8Bit(argv[2]));
  checkOverlay(overlayLoader);
  return 0;
}

#include "plugintests.moc"
