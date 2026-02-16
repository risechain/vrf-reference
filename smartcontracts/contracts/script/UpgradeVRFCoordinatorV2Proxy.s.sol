// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "forge-std/Script.sol";
import "../src/VRFCoordinatorV2.sol"; 
import "@openzeppelin/contracts/interfaces/draft-IERC1822.sol"; // For proxiableUUID
import "@openzeppelin/contracts-upgradeable/proxy/utils/UUPSUpgradeable.sol"; // For upgradeTo
import "forge-std/console.sol";

contract UpgradeVRFCoordinatorV2Proxy is Script {
    function run() external returns (address newImplAddress) {
        // Load the proxy address from environment variables
        address proxyAddress = vm.envAddress("PROXY_ADDRESS");
        require(proxyAddress != address(0), "PROXY_ADDRESS must be set in .env");
        console.log("Proxy address to upgrade:", proxyAddress);

        // Get the deployer's private key for broadcasting the transaction
        uint256 deployerPrivateKey = vm.envUint("PRIVATE_KEY");
        require(deployerPrivateKey != 0, "PRIVATE_KEY must be set in .env");

        vm.startBroadcast(deployerPrivateKey);

        // 1. Deploy the new VRFCoordinatorV2 logic contract (V2, V3, etc.)
        VRFCoordinatorV2 newImplementation = new VRFCoordinatorV2();
        newImplAddress = address(newImplementation);
        console.log("New VRFCoordinatorV2 logic contract deployed to:", newImplAddress);

        // 2. Get a reference to the proxy contract
        UUPSUpgradeable proxy = UUPSUpgradeable(payable(proxyAddress));

        // 3. Call upgradeToAndCall on the proxy, pointing to the new logic contract
        // This call must be made by the current owner of the proxy
        // For UUPSUpgradeable v5.0.0, only upgradeToAndCall is available.
        // Pass empty bytes if no function call is needed on the new implementation during upgrade.
        proxy.upgradeToAndCall(newImplAddress, "");
        console.log("Proxy at", proxyAddress, "upgraded to new implementation at", newImplAddress);

        // Verify the new implementation address (optional)
        bytes32 PROXIABLE_UUID_SLOT = bytes32(uint256(keccak256("eip1967.proxy.uuid")) - 1);
        bytes32 currentProxiableUUID = vm.load(proxyAddress, PROXIABLE_UUID_SLOT);
        console.log("Current proxiableUUID of proxy:", vm.toString(currentProxiableUUID));

        bytes32 IMPL_SLOT = bytes32(uint256(keccak256("eip1967.proxy.implementation")) - 1);
        address currentImplementation = address(uint160(uint256(vm.load(proxyAddress, IMPL_SLOT))));
        console.log("Current implementation address from proxy storage:", currentImplementation);
        require(currentImplementation == newImplAddress, "Upgrade failed: Proxy not pointing to new implementation.");

        // Save new logic address to .env.upgraded
        string memory upgradedEnvVar = string.concat("NEW_LOGIC_ADDRESS=", vm.toString(newImplAddress));
        vm.writeFile(".env.upgraded", upgradedEnvVar);
        console.log("New logic address saved to .env.upgraded");

        vm.stopBroadcast();
        return newImplAddress;
    }
}
