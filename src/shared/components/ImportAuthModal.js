"use client";

import PropTypes from "prop-types";
import { Modal } from "@/shared/components";
import AuthJsonImportPanel, { getAuthJsonImportConfig } from "./AuthJsonImportPanel";

/**
 * Import auth JSON for providers whose Connect flow has its own modal (Kiro,
 * Cursor, Zed, GitLab, Xiaomi MiMo, iFlow): exported auth files or pasted JSON
 * become OAuth connections for the current provider.
 */
export default function ImportAuthModal({ isOpen, provider, providerName, onSuccess, onClose }) {
  if (!provider) return null;
  return (
    <Modal
      isOpen={isOpen}
      title={`Import ${providerName || provider} auth`}
      onClose={onClose}
      size="lg"
    >
      <AuthJsonImportPanel
        provider={provider}
        config={getAuthJsonImportConfig(provider, providerName)}
        onCancel={onClose}
        onResult={({ imported, failed }) => {
          if (imported > 0) onSuccess?.();
          if (imported > 0 && failed === 0) onClose();
        }}
      />
    </Modal>
  );
}

ImportAuthModal.propTypes = {
  isOpen: PropTypes.bool.isRequired,
  provider: PropTypes.string,
  providerName: PropTypes.string,
  onSuccess: PropTypes.func,
  onClose: PropTypes.func.isRequired,
};
