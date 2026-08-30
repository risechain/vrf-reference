// SPDX-License-Identifier: MIT
pragma solidity ^0.8.24;

import "@openzeppelin/contracts-upgradeable/proxy/utils/Initializable.sol";
import "@openzeppelin/contracts-upgradeable/proxy/utils/UUPSUpgradeable.sol";
import "@openzeppelin/contracts-upgradeable/access/OwnableUpgradeable.sol";

interface IVRFConsumer {
    function rawFulfillRandomNumbers(
        uint256 requestId,
        uint256[] calldata randomNumbers
    ) external;
}


/**
 * @title VRFCoordinatorV2
 * @notice Enhanced VRF Coordinator with proof verification - Version 2 (Upgradeable)
 * @dev This is an upgradeable version of the VRFCoordinator.
 */
contract VRFCoordinatorV2 is Initializable, UUPSUpgradeable, OwnableUpgradeable {
    // --- Storage layout must match the original contract --- //
    // UUPSUpgradeable and OwnableUpgradeable will add their own storage variables.
    // Ensure new state variables are added at the end to maintain storage compatibility for upgrades.

    uint256 private constant MAX_NUMBERS = 255;
    uint256 private requestCounter;
    mapping(uint256 => address) public requestToSender;
    mapping(uint256 => uint256) private requestToSeed;
    mapping(uint256 => bool) public fulfilled;

    // Backend's address and public key hash that's authorized to fulfill VRF requests
    address public backend;
    bytes32 public backendPubKeyHash;
    // address public owner; // Removed, OwnableUpgradeable provides this
    
    // --- Events --- //
    event RequestRaised(
        uint256 indexed requestId,
        address indexed requester,
        uint32 numNumbers,
        uint256 clientSeed
    );
    event RequestFulfilled(uint256 indexed requestId);
    event BackendUpdated(address indexed oldBackend, address indexed newBackend);
    // Event for OwnerUpdated is part of OwnableUpgradeable

    // --- New variables in V2 (ensure these were added after original deployment if this was already live) --- //
    // If this contract is being made upgradeable from a non-upgradeable V2, 
    // these variables should already exist in this order.
    // If this is a new deployment, order is fine.
    uint256 public maxGasPerFulfillment;

    // --- Initializer --- //
    /// @custom:oz-upgrades-unsafe-allow constructor
    constructor() {
        _disableInitializers();
    }

    function initialize(
        address initialOwner,
        address initialBackend,
        bytes32 initialBackendPubKeyHash,
        uint256 initialMaxGasPerFulfillment
    ) public initializer {
        __Ownable_init(initialOwner);

        require(initialBackend != address(0), "Invalid backend address");
        require(initialBackendPubKeyHash != bytes32(0), "Invalid public key hash");

        backend = initialBackend;
        backendPubKeyHash = initialBackendPubKeyHash;
        maxGasPerFulfillment = initialMaxGasPerFulfillment;
        // requestCounter is already 0 by default
    }

    // --- Functions --- //
    function requestRandomNumbers(
        uint32 numNumbers,
        uint256 clientSeed
    ) external returns (uint256 id) {
        require(numNumbers > 0 && numNumbers <= MAX_NUMBERS, "bad count");
        id = ++requestCounter;
        requestToSender[id] = msg.sender;
        requestToSeed[id] = clientSeed;
        emit RequestRaised(id, msg.sender, numNumbers, clientSeed);
    }

    function getClientSeed(uint256 requestId) public view returns (uint256) {
        return requestToSeed[requestId];
    }

    function fulfillRequest(
        uint256 requestId,
        uint256[] calldata randomNumbers,
        bytes calldata proof
    ) external {
        require(msg.sender == backend, "unauthorized");
        address consumer = requestToSender[requestId];
        require(consumer != address(0), "unknown id");
        require(!fulfilled[requestId], "already fulfilled");
        
        // Verify the proof
        bytes32 dataHash = keccak256(abi.encode(
            requestId, 
            getClientSeed(requestId), 
            randomNumbers
        ));
        
        require(verifyProof(dataHash, proof), "invalid proof");
        
        fulfilled[requestId] = true;
        
        // Forward the random numbers to the consumer
        IVRFConsumer(consumer).rawFulfillRandomNumbers(requestId, randomNumbers);        
        emit RequestFulfilled(requestId);
    }
    
    function verifyProof(bytes32 dataHash, bytes calldata proof) internal view returns (bool) {
        require(proof.length == 65, "invalid proof length");
        
        bytes32 r;
        bytes32 s;
        uint8 v;
        
        assembly {
            r := calldataload(proof.offset)
            s := calldataload(add(proof.offset, 32))
            v := byte(0, calldataload(add(proof.offset, 64)))
        }
        
        if (v < 27) {
            v += 27;
        }

        // Reject signatures whose s value lies in the upper half of the curve order. Every ECDSA
        // signature has a second, equally valid encoding, and rejecting the high-s form makes the
        // accepted proof for a given fulfillment unique.
        require(
            uint256(s) <= 0x7FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF5D576E7357A4501DDFE92F46681B20A0,
            "invalid proof s value"
        );

        address signer = ecrecover(dataHash, v, r, s);

        // ecrecover returns the zero address when the signature is malformed. Reject that case
        // explicitly instead of comparing the hash of the zero address against the stored value.
        if (signer == address(0)) {
            return false;
        }

        bytes32 signerHash = keccak256(abi.encodePacked(signer));
        
        return signerHash == backendPubKeyHash;
    }
    
    function updateBackend(address newBackend, bytes32 newBackendPubKeyHash) external onlyOwner {
        require(newBackend != address(0), "Invalid backend address");
        require(newBackendPubKeyHash != bytes32(0), "Invalid public key hash");
        
        address oldBackend = backend;
        backend = newBackend;
        backendPubKeyHash = newBackendPubKeyHash;
        
        emit BackendUpdated(oldBackend, newBackend);
    }
    
    // --- New functions in V2 --- //
    
    /**
     * @notice Get the current version of the contract
     * @return Version string
     */
    function version() external pure returns (string memory) {
        return "2.0.0";
    }
    
    /**
     * @notice Set the maximum gas allowed for request fulfillment
     * @param maxGas Maximum gas in wei
     */
    function setMaxGasPerFulfillment(uint256 maxGas) external onlyOwner {
        maxGasPerFulfillment = maxGas;
    }
    
    // --- UUPS Upgrade Function --- //
    function _authorizeUpgrade(address newImplementation) internal override onlyOwner {}
}
