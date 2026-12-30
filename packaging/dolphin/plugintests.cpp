#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KOverlayIconPlugin>
#include <KPluginFactory>
#include <KPluginMetaData>
#include <QAction>
#include <QApplication>
#include <QClipboard>
#include <QComboBox>
#include <QDesktopServices>
#include <QDialog>
#include <QDir>
#include <QEventLoop>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLabel>
#include <QLineEdit>
#include <QLocalServer>
#include <QLocalSocket>
#include <QPluginLoader>
#include <QPushButton>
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
      const auto reply = answer(line);
      if (reply.value(QStringLiteral("__drop_without_reply")).toBool()) {
        client->disconnectFromServer();
        continue;
      }
      client->write(QJsonDocument(reply).toJson(QJsonDocument::Compact));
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
  require(requests.removeAll("capabilities") == 1,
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
           Case{"icloud",
                1,
                {name},
                {{"url", "https://www.icloud.com/iclouddrive"}},
                1,
                {}},
           Case{"ext.acme.cloud",
                1,
                {name},
                {{"url", "https://cloud.test/a"},
                 {"server", "https://cloud.test"}},
                1,
                {}},
           Case{"ext.invalid", 1, {name}, good, 0, {}},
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

void checkSharing(KAbstractFileItemActionPlugin *plugin) {
  Browser browser;
  QDesktopServices::setUrlHandler("https", &browser, "open");
  QJsonObject account{{"label", "Team"},        {"account_id", "two"},
                      {"provider", "onedrive"}, {"drive_id", "drive"},
                      {"root_id", "root"},      {"mount_path", "/cloud/team"},
                      {"mounted", true},        {"recovery_only", false}};
  const QString expires =
      QDate::currentDate().addDays(7).toString(Qt::ISODate);
  QJsonObject sharingReply{
      {"item_name", "Budget.xlsx"},
      {"url", "https://contoso.sharepoint.com/sites/team/Budget.xlsx"},
      {"native",
       QJsonObject{
           {"confirmation",
            QJsonObject{{"collection", "drive"},
                        {"item_id", "item-77"},
                        {"revision", "\"etag-77\""},
                        {"kind", "file"}}},
           {"audiences", QJsonArray{"organization", "anyone"}},
           {"access_levels", QJsonArray{"view", "edit"}},
           {"supports_expiration", true},
           {"expiration_required", false}}}};
  QJsonObject createReply{{"url", "https://1drv.ms/x/s!CreatedInDolphin"}};

  QJsonObject capabilitiesReply{
      {"capabilities",
       QJsonObject{{"item-sharing", 1}, {"create-share-link", 1}}}};
  QList<QByteArray> requests;
  auto *server = serve(requests, [&](const QByteArray &line) -> QJsonObject {
    if (line == "status")
      return {{"accounts", QJsonArray{account}}};
    if (line == "capabilities")
      return capabilitiesReply;
    if (line.startsWith("item-sharing "))
      return sharingReply;
    if (line.startsWith("create-share-link "))
      return createReply;
    return {{"refusal", "unknown path"}};
  });

  QWidget parent;
  KFileItemList items{KFileItem(
      QUrl::fromLocalFile("/cloud/team/Budget.xlsx"), "text/plain", S_IFREG)};
  for (const auto *provider : {"icloud", "dropbox", "ext.acme.cloud"}) {
    account["provider"] = provider;
    const auto menu = plugin->actions(KFileItemListProperties(items), &parent);
    require(menu.size() == (account["provider"] == "icloud" ? 0 : 1),
            "sharing must exclude iCloud and include plugins and Dropbox");
  }
  account["provider"] = "onedrive";
  const auto actions =
      plugin->actions(KFileItemListProperties(items), &parent);
  QAction *manageAction = nullptr;
  for (auto *act : actions) {
    if (act->text().remove('&') == QStringLiteral("Manage Sharing…"))
      manageAction = act;
  }
  require(manageAction != nullptr, "Manage Sharing… action must be offered");

  QEventLoop loop;
  QDialog *dialog = nullptr;
  QTimer poll;
  QObject::connect(&poll, &QTimer::timeout, &loop, [&] {
    for (auto *w : QApplication::topLevelWidgets()) {
      if (auto *d = qobject_cast<QDialog *>(w); d && d->isVisible()) {
        dialog = d;
        loop.quit();
        return;
      }
    }
  });
  poll.start(10);
  QTimer::singleShot(2000, &loop, &QEventLoop::quit);
  manageAction->trigger();
  loop.exec();
  poll.stop();
  require(dialog != nullptr, "Manage Sharing QDialog must open");

  auto *audienceBox = dialog->findChild<QComboBox *>(QStringLiteral("audienceCombo"));
  auto *accessBox = dialog->findChild<QComboBox *>(QStringLiteral("accessCombo"));
  auto *expireEdit = dialog->findChild<QLineEdit *>(QStringLiteral("expirationEdit"));
  auto *createBtn = dialog->findChild<QPushButton *>(QStringLiteral("createShareLinkButton"));
  auto *openBrowserBtn = dialog->findChild<QPushButton *>(QStringLiteral("openBrowserButton"));
  require(audienceBox && accessBox && expireEdit && createBtn && openBrowserBtn,
          "Manage Sharing QDialog controls must exist");

  openBrowserBtn->click();
  require(browser.opened.size() == 1 &&
              browser.opened.first().toString(QUrl::FullyEncoded) ==
                  "https://contoso.sharepoint.com/sites/team/Budget.xlsx",
          "Open in Browser button must open verified sharing page");

  audienceBox->setCurrentIndex(1);
  accessBox->setCurrentIndex(1);
  expireEdit->setText(expires);

  auto *createdEdit = dialog->findChild<QLineEdit *>(QStringLiteral("createdLinkEdit"));
  auto *copyBtn = dialog->findChild<QPushButton *>(QStringLiteral("copyLinkButton"));
  auto *openLinkBtn = dialog->findChild<QPushButton *>(QStringLiteral("openLinkButton"));
  require(createdEdit && copyBtn && openLinkBtn,
          "Created link widgets must exist");

  QEventLoop createLoop;
  QTimer createPoll;
  QObject::connect(&createPoll, &QTimer::timeout, &createLoop, [&] {
    if (!createdEdit->text().isEmpty())
      createLoop.quit();
  });
  createPoll.start(10);
  QTimer::singleShot(2000, &createLoop, &QEventLoop::quit);
  createBtn->click();
  createLoop.exec();
  createPoll.stop();

  require(createdEdit->text() ==
              QLatin1String("https://1drv.ms/x/s!CreatedInDolphin"),
          "created 1drv.ms link must be verified and displayed");
  copyBtn->click();
  require(QGuiApplication::clipboard()->text() ==
              QLatin1String("https://1drv.ms/x/s!CreatedInDolphin"),
          "Copy Link must copy the verified link");
  openLinkBtn->click();
  require(browser.opened.last().toString(QUrl::FullyEncoded) ==
              "https://1drv.ms/x/s!CreatedInDolphin",
          "Open Link must open the verified created link");

  const QByteArray createVerb("create-share-link ");
  require(requests.last().startsWith(createVerb),
          "create-share-link request must be sent");
  const auto sent =
      QJsonDocument::fromJson(requests.last().mid(createVerb.size())).object();
  require(sent["audience"].toString() == QLatin1String("anyone") &&
              sent["access"].toString() == QLatin1String("edit") &&
              sent["expires_on"].toString() == expires &&
              sent["confirmation"].toObject()["item_id"].toString() ==
                  QLatin1String("item-77"),
          "create-share-link payload must match selected controls and confirmation");

  auto *createdSummary =
      dialog->findChild<QLabel *>(QStringLiteral("createdSummaryLabel"));
  require(createdSummary &&
              createdSummary->text().contains(QLatin1String("edit")),
          "created link block must display immutable submitted grant summary");

  // Changing an option clears the created link immediately, and a failed retry keeps it cleared.
  accessBox->setCurrentIndex(0);
  require(createdEdit->text().isEmpty() && !createdEdit->isVisible(),
          "changing grant options must immediately clear and hide previous link");

  createReply = QJsonObject{{"__drop_without_reply", true}};
  createBtn->click();
  {
    QEventLoop waitLoop;
    QTimer::singleShot(80, &waitLoop, &QEventLoop::quit);
    waitLoop.exec();
  }
  require(createdEdit->text().isEmpty() && !createdEdit->isVisible(),
          "dropped create-share-link reply must keep previous sharing link cleared");
  bool sawUncertainty = false;
  for (auto *lbl : dialog->findChildren<QLabel *>()) {
    if (lbl->isVisible() &&
        lbl->text().contains(QLatin1String(
            "could not confirm whether the sharing link was created"))) {
      sawUncertainty = true;
      break;
    }
  }
  require(sawUncertainty,
          "dropped create-share-link reply must surface uncertainty warning instead of unreachable");

  createReply = QJsonObject{
      {"code", "item_changed"},
      {"refusal", "RAW_ENGLISH_DAEMON_REFUSAL"}};
  createBtn->click();
  {
    QEventLoop waitLoop;
    QTimer::singleShot(80, &waitLoop, &QEventLoop::quit);
    waitLoop.exec();
  }
  bool sawLocalizedItemChanged = false;
  for (auto *lbl : dialog->findChildren<QLabel *>()) {
    if (lbl->isVisible() &&
        !lbl->text().contains(QLatin1String("RAW_ENGLISH_DAEMON_REFUSAL")) &&
        lbl->text().contains(QLatin1String("changed"))) {
      sawLocalizedItemChanged = true;
      break;
    }
  }
  require(sawLocalizedItemChanged,
          "refusal codes must map through i18n(...) rather than displaying raw daemon refusal text");

  // Mid-dialog withdrawal of create-share-link capability must transmit zero
  // create-share-link requests and show pre-send capability guidance (never uncertainty).
  capabilitiesReply =
      QJsonObject{{"capabilities", QJsonObject{{"item-sharing", 1}}}};
  requests.clear();
  createBtn->click();
  {
    QEventLoop waitLoop;
    QTimer::singleShot(80, &waitLoop, &QEventLoop::quit);
    waitLoop.exec();
  }
  for (const auto &reqLine : requests) {
    require(!reqLine.startsWith("create-share-link"),
            "withdrawn create-share-link capability must send zero create-share-link requests");
  }
  bool sawCapabilityGuidance = false;
  bool sawFalseUncertainty = false;
  for (auto *lbl : dialog->findChildren<QLabel *>()) {
    if (!lbl->isVisible())
      continue;
    if (lbl->text().contains(QLatin1String("cannot manage cloud sharing")))
      sawCapabilityGuidance = true;
    if (lbl->text().contains(QLatin1String(
            "could not confirm whether the sharing link was created")))
      sawFalseUncertainty = true;
  }
  require(sawCapabilityGuidance && !sawFalseUncertainty,
          "missing create-share-link capability must show capability guidance, never uncertainty");

  dialog->close();

  // L5: Withdrawing create-share-link capability WHILE item-sharing is in
  // flight (after actions() built the menu with create-share-link: 1) must
  // refresh capabilities before presenting the dialog and suppress Create!
  capabilitiesReply = QJsonObject{
      {"capabilities",
       QJsonObject{{"item-sharing", 1}, {"create-share-link", 1}}}};
  bool withdrawDuringInquiry = true;
  stopServing(server);
  server = serve(requests, [&](const QByteArray &line) -> QJsonObject {
    if (line == "status")
      return {{"accounts", QJsonArray{account}}};
    if (line == "capabilities")
      return capabilitiesReply;
    if (line.startsWith("item-sharing ")) {
      if (withdrawDuringInquiry) {
        capabilitiesReply =
            QJsonObject{{"capabilities", QJsonObject{{"item-sharing", 1}}}};
      }
      return sharingReply;
    }
    if (line.startsWith("create-share-link "))
      return createReply;
    return {{"refusal", "unknown path"}};
  });

  const auto inflightActions =
      plugin->actions(KFileItemListProperties(items), &parent);
  QAction *inflightManage = nullptr;
  for (auto *act : inflightActions) {
    if (act->text().remove('&') == QStringLiteral("Manage Sharing…"))
      inflightManage = act;
  }
  require(inflightManage != nullptr,
          "Manage Sharing… action must be created while both capabilities are 1");
  QDialog *inflightDialog = nullptr;
  {
    QEventLoop openLoop;
    QTimer openPoll;
    QObject::connect(&openPoll, &QTimer::timeout, &openLoop, [&] {
      for (auto *w : QApplication::topLevelWidgets()) {
        if (auto *d = qobject_cast<QDialog *>(w); d && d->isVisible()) {
          inflightDialog = d;
          openLoop.quit();
          return;
        }
      }
    });
    openPoll.start(10);
    QTimer::singleShot(2000, &openLoop, &QEventLoop::quit);
    inflightManage->trigger();
    openLoop.exec();
    openPoll.stop();
  }
  require(inflightDialog != nullptr,
          "Manage Sharing QDialog must open after mid-inquiry capability refresh");
  require(inflightDialog->findChild<QPushButton *>(
              QStringLiteral("openBrowserButton")) != nullptr &&
              inflightDialog->findChild<QPushButton *>(
                  QStringLiteral("createShareLinkButton")) == nullptr,
          "create-share-link withdrawn during item-sharing inquiry must suppress Create button at dialog open");
  inflightDialog->close();
  withdrawDuringInquiry = false;

  // Opening Manage Sharing when daemon advertises item-sharing: 1 without
  // create-share-link must suppress native create controls while keeping browser handoff.
  const auto browseOnlyActions =
      plugin->actions(KFileItemListProperties(items), &parent);
  QAction *browseOnlyManage = nullptr;
  for (auto *act : browseOnlyActions) {
    if (act->text().remove('&') == QStringLiteral("Manage Sharing…"))
      browseOnlyManage = act;
  }
  require(browseOnlyManage != nullptr,
          "Manage Sharing… must still appear for browser inspection when item-sharing == 1");
  QDialog *browseOnlyDialog = nullptr;
  {
    QEventLoop openLoop;
    QTimer openPoll;
    QObject::connect(&openPoll, &QTimer::timeout, &openLoop, [&] {
      for (auto *w : QApplication::topLevelWidgets()) {
        if (auto *d = qobject_cast<QDialog *>(w); d && d->isVisible()) {
          browseOnlyDialog = d;
          openLoop.quit();
          return;
        }
      }
    });
    openPoll.start(10);
    QTimer::singleShot(2000, &openLoop, &QEventLoop::quit);
    browseOnlyManage->trigger();
    openLoop.exec();
    openPoll.stop();
  }
  require(browseOnlyDialog != nullptr,
          "browser-only Manage Sharing QDialog must open");
  require(browseOnlyDialog->findChild<QPushButton *>(
              QStringLiteral("openBrowserButton")) != nullptr &&
              browseOnlyDialog->findChild<QPushButton *>(
                  QStringLiteral("createShareLinkButton")) == nullptr,
          "dialog without create-share-link capability must omit Create Sharing Link button");
  browseOnlyDialog->close();

  account["provider"] = "dropbox";
  sharingReply = QJsonObject{
      {"item_name", "Budget.xlsx"},
      {"url", "https://www.dropbox.com/home/Budget.xlsx"},
      {"restriction_code", "dropbox_oauth_scope"}};
  const auto dropboxActions =
      plugin->actions(KFileItemListProperties(items), &parent);
  require(dropboxActions.size() == 1, "Dropbox sharing action");
  dialog = nullptr;
  poll.start(10);
  QTimer::singleShot(2000, &loop, &QEventLoop::quit);
  dropboxActions.first()->trigger();
  loop.exec();
  poll.stop();
  require(dialog != nullptr, "Dropbox sharing dialog");
  QString notice;
  for (auto *label : dialog->findChildren<QLabel *>())
    notice += label->text();
  for (const auto *text : {"sharing.read", "sharing.write", "Sign in again",
                           "Allow changes", "browser"})
    require(notice.contains(QLatin1String(text)), text);
  dialog->close();

  stopServing(server);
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
  checkSharing(plugin);

  QPluginLoader overlayLoader(QString::fromLocal8Bit(argv[2]));
  checkOverlay(overlayLoader);
  return 0;
}

#include "plugintests.moc"
