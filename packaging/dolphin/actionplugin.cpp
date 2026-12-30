#include "cirroveclient.h"

#include <KAbstractFileItemActionPlugin>
#include <KFileItem>
#include <KFileItemListProperties>
#include <KLocalizedString>
#include <KPluginFactory>
#include <QAction>
#include <QClipboard>
#include <QComboBox>
#include <QDateTime>
#include <QDesktopServices>
#include <QDialog>
#include <QDialogButtonBox>
#include <QFormLayout>
#include <QGuiApplication>
#include <QHBoxLayout>
#include <QIcon>
#include <QJsonArray>
#include <QLabel>
#include <QLineEdit>
#include <QPointer>
#include <QPushButton>
#include <QTimeZone>
#include <QVBoxLayout>
#include <QWidget>
#include <algorithm>

using namespace CirroveDolphin;

class CirroveFileItemActionPlugin final : public KAbstractFileItemActionPlugin {
  Q_OBJECT

public:
  explicit CirroveFileItemActionPlugin(QObject *parent, const QVariantList &)
      : KAbstractFileItemActionPlugin(parent) {}

  QList<QAction *> actions(const KFileItemListProperties &properties,
                           QWidget *parentWidget) override {
    const auto status = requestSync(QStringLiteral("status"));
    if (!status) {
      return {};
    }
    const auto mounts = mountsFromStatus(*status);
    QList<Selection> selection;
    QJsonObject identity;
    for (const auto &item : properties.items()) {
      if (!item.url().isLocalFile()) {
        return {};
      }
      const auto found = locate(mounts, item.url().toLocalFile());
      if (!found || found->relative.isEmpty() || found->identity.isEmpty() ||
          (!selection.isEmpty() && found->identity != identity)) {
        return {};
      }
      identity = found->identity;
      selection.push_back(Selection{found->relative, item.isDir()});
    }
    if (selection.isEmpty()) {
      return {};
    }

    auto result = offlineActions(identity, selection, parentWidget);
    const auto provider = identity.value(QStringLiteral("provider")).toString();
    if (selection.size() == 1 && opensInBrowser(provider)) {
      const auto reply = requestSync(QStringLiteral("capabilities"));
      if (reply) {
        if (supportsCapability(*reply, QStringLiteral("item-web-url"))) {
          result.append(browserAction(identity, selection.first().relative,
                                      parentWidget));
        }
        if (managesSharing(provider) &&
            supportsCapability(*reply, QStringLiteral("item-sharing"))) {
          result.append(sharingAction(identity, selection.first().relative,
                                      parentWidget));
        }
      }
    }
    return result;
  }

private:
  struct Selection {
    QString relative;
    bool directory;
  };

  static QIcon icon() {
    return QIcon::fromTheme(
        QStringLiteral("io.github.Dandiccf.Cirrove-symbolic"));
  }

  // The provider is only asked after the click, and never while Dolphin waits.
  QAction *browserAction(const QJsonObject &identity, const QString &relative,
                         QWidget *parentWidget) {
    auto *action = new QAction(icon(), i18n("Open in Browser"), parentWidget);
    connect(action, &QAction::triggered, this, [this, identity, relative] {
      // The daemon answers within seven seconds. Wait a little longer, so its
      // reason arrives instead of a timeout.
      requestAsync(
          this, QStringLiteral("item-web-url"),
          {{QStringLiteral("selection"), identity},
           {QStringLiteral("path"), relative}},
          [this,
           provider = identity.value(QStringLiteral("provider")).toString()](
              std::optional<QJsonObject> response) {
            if (!response) {
              Q_EMIT error(i18n("Cirrove service is not reachable"));
              return;
            }
            if (response->value(QStringLiteral("code")).toString() ==
                QLatin1String("pending_upload")) {
              Q_EMIT error(i18n("This item has not been uploaded to the cloud "
                                "yet. Try again after the upload."));
              return;
            }
            const auto url =
                response->contains(QStringLiteral("refusal"))
                    ? std::nullopt
                    : trustedBrowserUrl(
                          response->value(QStringLiteral("url")).toString(),
                          provider,
                          response->value(QStringLiteral("server")).toString());
            if (!url || !QDesktopServices::openUrl(*url)) {
              Q_EMIT error(
                  i18n("Cirrove could not open this item in the browser."));
            }
          },
          9000);
    });
    return action;
  }

  static QString sharingSummaryText(const QString &audience,
                                    const QString &access,
                                    const QString &expiresRaw) {
    QString base;
    if (audience == QLatin1String("organization")) {
      base = access == QLatin1String("edit")
                 ? i18n("People signed in to your organization will be able to "
                        "edit this item with this link.")
                 : i18n("People signed in to your organization will be able to "
                        "view this item with this link.");
    } else {
      base = access == QLatin1String("edit")
                 ? i18n("Anyone with this link will be able to edit this item.")
                 : i18n("Anyone with this link will be able to view this item.");
    }
    const auto trimmed = expiresRaw.trimmed();
    if (trimmed.isEmpty()) {
      return base + QLatin1Char(' ') + i18n("No expiration date.");
    }
    return base + QLatin1Char(' ') + i18n("Expires on") + QLatin1Char(' ') +
           trimmed + QLatin1Char('.');
  }

  static QString localizedSharingRestriction(const QString &code,
                                             const QString &fallback) {
    if (code == QLatin1String("mount_root")) {
      return i18n("Sharing links apply to a specific file or folder. Open this "
                  "drive in the browser to view or manage drive-level access.");
    }
    if (code == QLatin1String("read_only_mount")) {
      return i18n("Allow changes is off for this connection. Turn on Allow "
                  "changes in Cirrove to create sharing links here, or open "
                  "this item in the browser.");
    }
    if (code == QLatin1String("nextcloud_mutable_path")) {
      return i18n("Nextcloud's sharing API addresses items by path rather than "
                  "immutable file ID, so Cirrove does not create Nextcloud "
                  "sharing links directly. Open this item in Nextcloud in your "
                  "browser to manage sharing safely.");
    }
    if (code == QLatin1String("dropbox_oauth_scope")) {
      return i18n("Creating Dropbox shared links requires the Dropbox "
                  "sharing.write permission, which Cirrove does not request by "
                  "default so existing read and file-write grants need no "
                  "extra scope. Open this item in Dropbox in your browser to "
                  "create or manage shared links.");
    }
    if (code == QLatin1String("onenote_package")) {
      return i18n("OneNote notebooks and cloud packages cannot be shared with "
                  "a link here. Open this item in the browser to manage "
                  "notebook sharing.");
    }
    if (code == QLatin1String("shortcut_target")) {
      return i18n("Shortcuts cannot be shared directly. Open this item in the "
                  "browser to manage sharing on its target.");
    }
    if (code == QLatin1String("permission_denied")) {
      return i18n("This account does not have permission to change sharing for "
                  "this item. Open it in the browser to view current access.");
    }
    if (!fallback.isEmpty()) {
      return fallback;
    }
    return i18n("Sharing links cannot be created here. Open this item in the "
                "browser to manage sharing.");
  }

  static QString localizedSharingRefusal(const QString &code,
                                         bool creating = true) {
    if (code == QLatin1String("invalid_request")) {
      return i18n("The sharing request is not valid.");
    }
    if (code == QLatin1String("no_accounts")) {
      return i18n("This Cirrove service manages no accounts.");
    }
    if (code == QLatin1String("recovery_only")) {
      return i18n("This drive is mounted for recovery only.");
    }
    if (code == QLatin1String("mount_changed")) {
      return i18n("The drive or selection changed. Select the item again.");
    }
    if (code == QLatin1String("pending_upload")) {
      return i18n("This item has not been uploaded to the cloud yet. Try again "
                  "after the upload.");
    }
    if (code == QLatin1String("unsupported_provider")) {
      return i18n("This provider does not support cloud sharing links in "
                  "Cirrove.");
    }
    if (code == QLatin1String("not_found")) {
      return i18n("The item was not found in the cloud.");
    }
    if (code == QLatin1String("sign_in_required")) {
      return i18n("Sign in to this account again to manage sharing.");
    }
    if (code == QLatin1String("permission_denied")) {
      return i18n("This account does not have permission to change sharing for "
                  "this item.");
    }
    if (code == QLatin1String("policy_restricted")) {
      return i18n("Sharing link creation is restricted by provider or server "
                  "policy.");
    }
    if (code == QLatin1String("write_access_required")) {
      return i18n("Turn on Allow changes on this connection before creating a "
                  "sharing link.");
    }
    if (code == QLatin1String("item_changed")) {
      return i18n("This item changed since sharing options were loaded. Reopen "
                  "sharing and try again.");
    }
    if (code == QLatin1String("untrusted_url")) {
      return i18n("The provider returned an address that could not be "
                  "verified.");
    }
    if (code == QLatin1String("uncertain")) {
      return i18n("Cirrove could not confirm whether the sharing link was "
                  "created; check the item's sharing settings in the browser "
                  "before trying again.");
    }
    if (code == QLatin1String("unavailable")) {
      return i18n("Sharing could not be checked with the provider. Try again.");
    }
    return creating ? i18n("Cirrove could not create the sharing link.")
                    : i18n("Cirrove could not open sharing for this item.");
  }

  void presentSharingDialog(const QJsonObject &identity,
                            const QString &relative,
                            const SharingInquiry &inquiry,
                            bool canCreateLinks,
                            QWidget *parentWidget) {
    const auto provider =
        identity.value(QStringLiteral("provider")).toString();
    const auto label = identity.value(QStringLiteral("label")).toString();

    auto *dialog = new QDialog(parentWidget);
    dialog->setAttribute(Qt::WA_DeleteOnClose);
    dialog->setModal(true);
    dialog->setWindowTitle(i18n("Manage Sharing"));
    dialog->setMinimumWidth(460);

    auto *layout = new QVBoxLayout(dialog);
    const auto displayTitle = inquiry.itemName.isEmpty()
                                  ? relative.section(QLatin1Char('/'), -1)
                                  : inquiry.itemName;
    auto *titleLabel = new QLabel(displayTitle, dialog);
    auto font = titleLabel->font();
    font.setBold(true);
    titleLabel->setFont(font);
    titleLabel->setWordWrap(true);
    layout->addWidget(titleLabel);

    auto *accountLabel =
        new QLabel(label + QStringLiteral(" · ") + provider, dialog);
    layout->addWidget(accountLabel);

    auto *openBrowserBtn =
        new QPushButton(i18n("Open Sharing in Browser"), dialog);
    openBrowserBtn->setObjectName(QStringLiteral("openBrowserButton"));
    const QUrl pageUrl = inquiry.pageUrl;
    connect(openBrowserBtn, &QPushButton::clicked, dialog,
            [this, pageUrl] {
              if (!QDesktopServices::openUrl(pageUrl)) {
                Q_EMIT error(i18n("Could not open the browser."));
              }
            });
    layout->addWidget(openBrowserBtn);

    if (!inquiry.native.has_value() || !canCreateLinks) {
      const auto text =
          (inquiry.native.has_value() && !canCreateLinks)
              ? i18n("This Cirrove service cannot manage cloud sharing. Update "
                     "Cirrove first.")
              : localizedSharingRestriction(inquiry.restrictionCode,
                                            inquiry.restriction);
      auto *restrictionLabel = new QLabel(text, dialog);
      restrictionLabel->setWordWrap(true);
      layout->addWidget(restrictionLabel);
    } else {
      const auto native = *inquiry.native;
      auto *form = new QFormLayout();

      auto *audienceCombo = new QComboBox(dialog);
      audienceCombo->setObjectName(QStringLiteral("audienceCombo"));
      for (const auto &aud : native.audiences) {
        const auto text = aud == QLatin1String("organization")
                              ? i18n("People in your organization")
                              : i18n("Anyone with the link");
        audienceCombo->addItem(text, aud);
      }
      form->addRow(i18n("Audience"), audienceCombo);

      auto *accessCombo = new QComboBox(dialog);
      accessCombo->setObjectName(QStringLiteral("accessCombo"));
      for (const auto &acc : native.accessLevels) {
        const auto text =
            acc == QLatin1String("edit") ? i18n("Can edit") : i18n("Can view");
        accessCombo->addItem(text, acc);
      }
      form->addRow(i18n("Access"), accessCombo);

      auto *expirationEdit = new QLineEdit(dialog);
      expirationEdit->setObjectName(QStringLiteral("expirationEdit"));
      expirationEdit->setPlaceholderText(QStringLiteral("YYYY-MM-DD"));
      if (native.supportsExpiration) {
        form->addRow(i18n("Expiration date (YYYY-MM-DD)"), expirationEdit);
      } else {
        expirationEdit->setVisible(false);
      }
      layout->addLayout(form);

      if (native.supportsExpiration) {
        const QString hintText =
            native.expirationRequired
                ? i18n("An expiration date is required by server policy.")
                : i18n("Optional future UTC date in YYYY-MM-DD format.");
        auto *hintLabel = new QLabel(hintText, dialog);
        hintLabel->setWordWrap(true);
        layout->addWidget(hintLabel);
      }

      auto *summaryLabel = new QLabel(dialog);
      summaryLabel->setWordWrap(true);
      layout->addWidget(summaryLabel);

      auto *statusLabel = new QLabel(dialog);
      statusLabel->setWordWrap(true);
      statusLabel->setVisible(false);
      layout->addWidget(statusLabel);

      const auto refreshSummary = [audienceCombo, accessCombo, expirationEdit,
                                   summaryLabel,
                                   supportsExp = native.supportsExpiration] {
        const auto aud = audienceCombo->currentData().toString();
        const auto acc = accessCombo->currentData().toString();
        const auto exp = supportsExp ? expirationEdit->text() : QString();
        summaryLabel->setText(sharingSummaryText(aud, acc, exp));
      };
      connect(audienceCombo, &QComboBox::currentIndexChanged, dialog,
              [refreshSummary](int) { refreshSummary(); });
      connect(accessCombo, &QComboBox::currentIndexChanged, dialog,
              [refreshSummary](int) { refreshSummary(); });
      connect(expirationEdit, &QLineEdit::textChanged, dialog,
              [refreshSummary, statusLabel](const QString &) {
                statusLabel->setVisible(false);
                refreshSummary();
              });
      refreshSummary();

      auto *createBtn = new QPushButton(i18n("Create Sharing Link"), dialog);
      createBtn->setObjectName(QStringLiteral("createShareLinkButton"));
      layout->addWidget(createBtn);

      auto *createdWidget = new QWidget(dialog);
      createdWidget->setVisible(false);
      auto *createdLayout = new QVBoxLayout(createdWidget);
      createdLayout->setContentsMargins(0, 4, 0, 0);
      auto *createdSummaryLabel = new QLabel(createdWidget);
      createdSummaryLabel->setObjectName(QStringLiteral("createdSummaryLabel"));
      createdSummaryLabel->setWordWrap(true);
      createdLayout->addWidget(createdSummaryLabel);
      auto *createdEdit = new QLineEdit(createdWidget);
      createdEdit->setObjectName(QStringLiteral("createdLinkEdit"));
      createdEdit->setReadOnly(true);
      createdLayout->addWidget(createdEdit);

      auto *createdButtons = new QHBoxLayout();
      auto *copyBtn = new QPushButton(i18n("Copy Link"), createdWidget);
      copyBtn->setObjectName(QStringLiteral("copyLinkButton"));
      auto *openLinkBtn = new QPushButton(i18n("Open Link"), createdWidget);
      openLinkBtn->setObjectName(QStringLiteral("openLinkButton"));
      createdButtons->addWidget(copyBtn);
      createdButtons->addWidget(openLinkBtn);
      createdLayout->addLayout(createdButtons);
      layout->addWidget(createdWidget);

      const auto clearCreated = [createdWidget, createdEdit,
                                 createdSummaryLabel] {
        createdSummaryLabel->clear();
        createdEdit->clear();
        createdWidget->setVisible(false);
      };
      const auto setControlsEnabled =
          [audienceCombo, accessCombo, expirationEdit, createBtn](bool enabled) {
            audienceCombo->setEnabled(enabled);
            accessCombo->setEnabled(enabled);
            expirationEdit->setEnabled(enabled);
            createBtn->setEnabled(enabled);
          };

      connect(audienceCombo, &QComboBox::currentIndexChanged, dialog,
              [clearCreated, statusLabel](int) {
                clearCreated();
                statusLabel->setVisible(false);
              });
      connect(accessCombo, &QComboBox::currentIndexChanged, dialog,
              [clearCreated, statusLabel](int) {
                clearCreated();
                statusLabel->setVisible(false);
              });
      connect(expirationEdit, &QLineEdit::textChanged, dialog,
              [clearCreated](const QString &) { clearCreated(); });

      connect(copyBtn, &QPushButton::clicked, dialog, [createdEdit] {
        if (!createdEdit->text().isEmpty()) {
          QGuiApplication::clipboard()->setText(createdEdit->text());
        }
      });
      connect(openLinkBtn, &QPushButton::clicked, dialog,
              [this, createdEdit, provider, pinnedServer = inquiry.server] {
                const auto verified = trustedSharingUrl(
                    createdEdit->text(), provider, pinnedServer);
                if (!verified || !QDesktopServices::openUrl(*verified)) {
                  Q_EMIT error(i18n("Could not open the browser."));
                }
              });

      connect(
          createBtn, &QPushButton::clicked, dialog,
          [dialog, identity, relative, native, provider,
           pinnedServer = inquiry.server, audienceCombo, accessCombo,
           expirationEdit, statusLabel, createdWidget, createdEdit,
           createdSummaryLabel, clearCreated, setControlsEnabled] {
            clearCreated();
            QString normalizedExp;
            if (native.supportsExpiration) {
              const auto utcToday =
                  QDateTime::currentDateTimeUtc().date();
              const auto err = validateShareExpiration(
                  expirationEdit->text(), native.supportsExpiration,
                  native.expirationRequired, native.maxExpirationDays, utcToday,
                  &normalizedExp);
              if (err.has_value()) {
                statusLabel->setText(
                    *err == QLatin1String("required")
                        ? i18n("An expiration date is required by server "
                               "policy.")
                        : i18n("Enter a valid future UTC expiration date as "
                               "YYYY-MM-DD."));
                statusLabel->setVisible(true);
                return;
              }
            }
            const auto aud = audienceCombo->currentData().toString();
            const auto acc = accessCombo->currentData().toString();
            const auto submittedSummary =
                sharingSummaryText(aud, acc, normalizedExp);
            const auto body = createShareLinkBody(
                identity, relative, native.confirmation, aud, acc,
                normalizedExp);
            if (!controlRequestFits(QStringLiteral("create-share-link"),
                                    body)) {
              statusLabel->setText(i18n("The selected path is too long for a "
                                        "Cirrove sharing request."));
              statusLabel->setVisible(true);
              return;
            }
            statusLabel->setVisible(false);
            setControlsEnabled(false);

            QPointer<QDialog> liveDialog(dialog);
            requestAsync(
                dialog, QStringLiteral("capabilities"), {},
                [liveDialog, body, provider, pinnedServer, submittedSummary,
                 statusLabel, createdWidget, createdEdit, createdSummaryLabel,
                 clearCreated, setControlsEnabled](
                    std::optional<QJsonObject> capsReply) {
                  if (!liveDialog) {
                    return;
                  }
                  if (!capsReply) {
                    setControlsEnabled(true);
                    clearCreated();
                    statusLabel->setText(
                        i18n("Cirrove service is not reachable"));
                    statusLabel->setVisible(true);
                    return;
                  }
                  if (!supportsCapability(
                          *capsReply,
                          QStringLiteral("create-share-link"))) {
                    setControlsEnabled(true);
                    clearCreated();
                    statusLabel->setText(
                        i18n("This Cirrove service cannot manage cloud "
                             "sharing. Update Cirrove first."));
                    statusLabel->setVisible(true);
                    return;
                  }
                  requestMutationAsync(
                      liveDialog.data(), QStringLiteral("create-share-link"),
                      body,
                      [liveDialog, provider, pinnedServer, submittedSummary,
                       statusLabel, createdWidget, createdEdit,
                       createdSummaryLabel, clearCreated, setControlsEnabled](
                          std::optional<QJsonObject> response, bool sent) {
                        if (!liveDialog) {
                          return;
                        }
                        setControlsEnabled(true);
                        if (!response) {
                          clearCreated();
                          statusLabel->setText(
                              sent ? localizedSharingRefusal(
                                         QStringLiteral("uncertain"))
                                   : i18n("Cirrove service is not reachable"));
                          statusLabel->setVisible(true);
                          return;
                        }
                        if (response->contains(QStringLiteral("refusal")) ||
                            response->contains(QStringLiteral("code"))) {
                          clearCreated();
                          statusLabel->setText(localizedSharingRefusal(
                              response->value(QStringLiteral("code"))
                                  .toString(),
                              true));
                          statusLabel->setVisible(true);
                          return;
                        }
                        const auto verified = verifyCreatedShareReply(
                            *response, provider, pinnedServer);
                        if (!verified) {
                          clearCreated();
                          statusLabel->setText(localizedSharingRefusal(
                              QStringLiteral("uncertain")));
                          statusLabel->setVisible(true);
                          return;
                        }
                        const auto encoded =
                            verified->toString(QUrl::FullyEncoded);
                        createdSummaryLabel->setText(submittedSummary);
                        createdEdit->setText(encoded);
                        createdWidget->setVisible(true);
                      },
                      11000);
                });
          });
    }

    auto *buttons =
        new QDialogButtonBox(QDialogButtonBox::Close, dialog);
    connect(buttons, &QDialogButtonBox::rejected, dialog, &QDialog::reject);
    layout->addWidget(buttons);

    dialog->show();
  }

  QAction *sharingAction(const QJsonObject &identity, const QString &relative,
                         QWidget *parentWidget) {
    auto *action =
        new QAction(icon(), i18n("Manage Sharing…"), parentWidget);
    QPointer<QWidget> liveParent(parentWidget);
    connect(action, &QAction::triggered, this,
            [this, identity, relative, liveParent] {
              const QJsonObject body{{QStringLiteral("selection"), identity},
                                     {QStringLiteral("path"), relative}};
              if (!controlRequestFits(QStringLiteral("item-sharing"), body)) {
                Q_EMIT error(i18n("The selected path is too long for a "
                                  "Cirrove sharing request."));
                return;
              }
              requestAsync(
                  this, QStringLiteral("item-sharing"), body,
                  [this, identity, relative,
                   liveParent](std::optional<QJsonObject> response) {
                    if (!response) {
                      Q_EMIT error(i18n("Cirrove service is not reachable"));
                      return;
                    }
                    if (response->contains(QStringLiteral("refusal")) ||
                        response->contains(QStringLiteral("code"))) {
                      Q_EMIT error(localizedSharingRefusal(
                          response->value(QStringLiteral("code")).toString(),
                          false));
                      return;
                    }
                    const auto parsed = parseSharingReply(
                        *response,
                        identity.value(QStringLiteral("provider")).toString());
                    if (!parsed) {
                      Q_EMIT error(
                          i18n("Cirrove could not open sharing for this item."));
                      return;
                    }
                    if (!parsed->native.has_value()) {
                      presentSharingDialog(identity, relative, *parsed, false,
                                           liveParent.data());
                      return;
                    }
                    requestAsync(
                        this, QStringLiteral("capabilities"), {},
                        [this, identity, relative, inquiry = *parsed,
                         liveParent](std::optional<QJsonObject> capsReply) {
                          const bool canCreate =
                              capsReply.has_value() &&
                              supportsCapability(
                                  *capsReply,
                                  QStringLiteral("create-share-link"));
                          presentSharingDialog(identity, relative, inquiry,
                                               canCreate, liveParent.data());
                        });
                  },
                  9000);
            });
    return action;
  }

  QList<QAction *> offlineActions(const QJsonObject &identity,
                                  const QList<Selection> &selection,
                                  QWidget *parentWidget) {
    QJsonArray paths;
    for (const auto &item : selection) {
      paths.append(item.relative);
    }
    const auto reply = requestSync(QStringLiteral("paths-selected"),
                                   {{QStringLiteral("selection"), identity},
                                    {QStringLiteral("paths"), paths}});
    if (!reply) {
      return {};
    }
    const auto states = statesFromReply(*reply);
    if (states.size() != selection.size())
      return {};
    for (qsizetype i = 0; i < states.size(); ++i) {
      if (!states[i].refusal.isEmpty() ||
          states[i].path != selection[i].relative)
        return {};
    }
    const bool unpin = shouldUnpin(states);
    const bool foldersOnly =
        std::all_of(selection.cbegin(), selection.cend(),
                    [](const Selection &item) { return item.directory; });
    QString text;
    if (unpin) {
      text = i18n("Stop keeping offline");
    } else if (foldersOnly && selection.size() == 1) {
      text = i18n("Keep folder offline");
    } else if (foldersOnly) {
      text = i18n("Keep folders offline");
    } else {
      text = i18n("Keep offline");
    }

    auto makeAction = [&](const QString &caption, bool stop) {
      auto *action = new QAction(icon(), caption, parentWidget);
      connect(
          action, &QAction::triggered, this, [this, identity, selection, stop] {
            for (const auto &item : selection) {
              const auto verb = stop ? QStringLiteral("unpin-selected")
                                     : QStringLiteral("pin-selected");
              requestAsync(
                  this, verb, pinBody(identity, item.relative, item.directory),
                  [this](std::optional<QJsonObject> response) {
                    if (!response) {
                      Q_EMIT error(i18n("Cirrove service is not reachable"));
                      return;
                    }
                    const auto refusal =
                        response->value(QStringLiteral("refusal")).toString();
                    if (!refusal.isEmpty()) {
                      Q_EMIT error(i18n(
                          "Cirrove could not change offline availability"));
                    }
                  });
            }
          });
      return action;
    };
    QList<QAction *> actions;
    if (unpin && states.size() == 1 && !selection.first().directory &&
        states.first().kind == QStringLiteral("file") &&
        states.first().cachedOnly) {
      actions.append(makeAction(i18n("Keep current version offline"), false));
    }
    actions.append(makeAction(text, unpin));
    return actions;
  }
};

K_PLUGIN_CLASS_WITH_JSON(CirroveFileItemActionPlugin,
                         "cirrovefileitemaction.json")

#include "actionplugin.moc"
