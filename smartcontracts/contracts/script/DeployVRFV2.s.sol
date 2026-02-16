// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "forge-std/Script.sol";
import "@openzeppelin/contracts/proxy/transparent/TransparentUpgradeableProxy.sol";
import "@openzeppelin/contracts/proxy/transparent/ProxyAdmin.sol";
import "../src/VRFCoordinatorV2.sol";
import "../src/DiceGame.sol";

/**
 * @title DeployVRFV2Script
 * @notice Deploy a new V2 VRF Coordinator with a proper proxy setup
 */
contract DeployVRFV2Script is Script {
    function run() public {
        // Get deployment parameters from environment
        address deployer = vm.addr(vm.envUint("ALT_PRIVATE_KEY"));
        address backendAddress = vm.envOr("BACKEND_ADDRESS", address(0x6892850197B4e69514Fd6196477B763570ab23F5));
        
        // Calculate backend public key hash
        uint256 privateKey = vm.envUint("PRIVATE_KEY"); // Use primary key for backend signing
        address signerAddress = vm.addr(privateKey);
        bytes32 backendPubKeyHash = keccak256(abi.encodePacked(signerAddress));
        
        // Read the current VRF proxy to migrate information
        address oldVRFProxy = vm.envAddress("VRF_PROXY");
        
        console.log("Deployer address:", deployer);
        console.log("Backend address:", backendAddress);
        console.log("Backend signer public key hash:", vm.toString(backendPubKeyHash));
        console.log("Old VRF Proxy:", oldVRFProxy);
        
        vm.startBroadcast();
        
        // 1. Deploy the ProxyAdmin
        ProxyAdmin proxyAdmin = new ProxyAdmin(deployer);
        console.log("ProxyAdmin deployed at:", address(proxyAdmin));
        console.log("ProxyAdmin owner:", proxyAdmin.owner());
        
        // 2. Deploy the V2 implementation contract
        VRFCoordinatorV2 implementation = new VRFCoordinatorV2();
        console.log("V2 Implementation deployed at:", address(implementation));
        
        // Get current owner and backend from the old proxy if possible
        address currentOwner = deployer; // Default to deployer
        address currentBackend = backendAddress; // Default to provided backend

        try VRFCoordinatorV2(oldVRFProxy).owner() returns (address owner) {
            if (owner != address(0)) {
                currentOwner = owner;
                console.log("Using current owner from old proxy:", currentOwner);
            }
        } catch {
            console.log("Could not get owner from old proxy, using deployer");
        }

        try VRFCoordinatorV2(oldVRFProxy).backend() returns (address backend) {
            if (backend != address(0)) {
                currentBackend = backend;
                console.log("Using current backend from old proxy:", currentBackend);
            }
        } catch {
            console.log("Could not get backend from old proxy, using default");
        }
        
        // 3. Manually initialize storage for the V2 implementation
        // This simulates what would happen when we call initialize through the proxy
        // We're doing this to manually configure owner, backend, etc. without calling initialize
        bytes32 ownerSlot = keccak256(abi.encode("vrf.storage.owner"));
        bytes32 backendSlot = keccak256(abi.encode("vrf.storage.backend"));
        bytes32 backendPubKeyHashSlot = keccak256(abi.encode("vrf.storage.backendPubKeyHash"));
        
        vm.store(address(implementation), ownerSlot, bytes32(uint256(uint160(currentOwner))));
        vm.store(address(implementation), backendSlot, bytes32(uint256(uint160(currentBackend))));
        vm.store(address(implementation), backendPubKeyHashSlot, backendPubKeyHash);
        
        // 4. Deploy the TransparentUpgradeableProxy with empty init data
        // Since we've manually initialized the implementation storage
        TransparentUpgradeableProxy proxy = new TransparentUpgradeableProxy(
            address(implementation),
            address(proxyAdmin),
            ""
        );
        console.log("New VRF Proxy deployed at:", address(proxy));
        
        // 5. Verify the proxy is working by calling functions
        VRFCoordinatorV2 coordinator = VRFCoordinatorV2(address(proxy));
        
        try coordinator.version() returns (string memory version) {
            console.log("VRF Coordinator version:", version);
        } catch {
            console.log("Failed to get version");
        }
        
        try coordinator.backend() returns (address backend) {
            console.log("VRF Coordinator backend:", backend);
        } catch {
            console.log("Failed to get backend");
        }
        
        try coordinator.owner() returns (address owner) {
            console.log("VRF Coordinator owner:", owner);
        } catch {
            console.log("Failed to get owner");
        }
        
        // 6. Deploy DiceGame pointing to the new proxy
        DiceGame diceGame = new DiceGame(address(proxy));
        console.log("DiceGame deployed at:", address(diceGame));
        
        vm.stopBroadcast();
        
        // Log the deployment addresses for manual recording
        console.log("\nDeployment Addresses (copy these to your .env file):");
        console.log("==========================================");
        console.log("VRF_IMPLEMENTATION_V2=", address(implementation));
        console.log("PROXY_ADMIN_V2=", address(proxyAdmin));
        console.log("VRF_PROXY_V2=", address(proxy));
        console.log("DICE_GAME_V2=", address(diceGame));
        console.log("==========================================");
        
        // Also write to a file
        string memory deploymentInfo = string(abi.encodePacked(
            "VRF_IMPLEMENTATION_V2=", vm.toString(address(implementation)), "\n",
            "PROXY_ADMIN_V2=", vm.toString(address(proxyAdmin)), "\n",
            "VRF_PROXY_V2=", vm.toString(address(proxy)), "\n",
            "DICE_GAME_V2=", vm.toString(address(diceGame)), "\n"
        ));
        
        try vm.writeFile("./deployment-v2.env", deploymentInfo) {
            console.log("Deployment addresses saved to ./deployment-v2.env");
        } catch {
            console.log("Could not write deployment info to file. Please copy the addresses above manually.");
        }
    }
}
