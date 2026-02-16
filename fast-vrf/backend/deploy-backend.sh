#!/bin/bash
set -e

echo "🚀 Deploying VRF Backend to Fly.io..."

# Check if app exists
if ! fly apps list | grep -q "shred-vrf"; then
    echo "App shred-vrf not found. Please create it first with:"
    echo "fly apps create shred-vrf --region iad"
    exit 1
fi

# Deploy the application
echo "Deploying backend with enhanced observability..."
fly deploy --app shred-vrf -c fly.shred.toml

echo "✅ VRF Backend deployed successfully!"
echo ""
echo "Verify deployment:"
echo "  fly logs -a shred-vrf"
echo "  fly status -a shred-vrf"