// AxilRam::<16, 10, 2, false>  (src/root.wire)
`timescale 1ns / 1ns
module AxilRam (
    input wire clk,
    input wire rst,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [9:0] s_axil_awaddr,
    input wire [2:0] s_axil_awprot,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire s_axil_awvalid,
    input wire [15:0] s_axil_wdata,
    input wire [1:0] s_axil_wstrb,
    input wire s_axil_wvalid,
    input wire s_axil_bready,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [9:0] s_axil_araddr,
    input wire [2:0] s_axil_arprot,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire s_axil_arvalid,
    input wire s_axil_rready,
    output wire s_axil_awready,
    output wire s_axil_wready,
    output wire [1:0] s_axil_bresp,
    output wire s_axil_bvalid,
    output wire s_axil_arready,
    output wire [15:0] s_axil_rdata,
    output wire [1:0] s_axil_rresp,
    output wire s_axil_rvalid
);
    localparam [1:0] Resp_Okay = 2'd0;
    reg [15:0] ram [0:511];
    integer ram_i;
    initial begin
        for (ram_i = 0; ram_i < 512; ram_i = ram_i + 1) begin
            ram[ram_i] = 16'd0;
        end
    end
    reg write_ready;
    initial write_ready = 1'b0;
    reg bvalid;
    initial bvalid = 1'b0;
    reg arready;
    initial arready = 1'b0;
    reg rvalid;
    initial rvalid = 1'b0;
    reg [15:0] word;
    initial word = 16'd0;
    wire [15:0] rdata = word;
    wire taken = s_axil_rready;
    wire write = s_axil_awvalid & s_axil_wvalid & (~bvalid | s_axil_bready) & ~write_ready;
    wire read = s_axil_arvalid & (~rvalid | taken) & ~arready;
    wire [8:0] ram_t0 = s_axil_awaddr[9:1];
    wire ram_t1 = write ? 1'b1 : 1'b0;
    always @(posedge clk) begin
        if (rst) begin
            write_ready <= 1'b0;
            bvalid <= 1'b0;
            arready <= 1'b0;
            rvalid <= 1'b0;
        end else begin
            write_ready <= write;
            bvalid <= write | (bvalid & ~s_axil_bready);
            arready <= read;
            rvalid <= read | (rvalid & ~taken);
        end
    end
    always @(posedge clk) begin
        word <= read ? ram[s_axil_araddr[9:1]] : word;
    end
    always @(posedge clk) begin
        if (ram_t1 & s_axil_wstrb[0]) ram[ram_t0][7:0] <= s_axil_wdata[7:0];
        if (ram_t1 & s_axil_wstrb[1]) ram[ram_t0][15:8] <= s_axil_wdata[15:8];
    end
    assign s_axil_awready = write_ready;
    assign s_axil_wready = write_ready;
    assign s_axil_bresp = Resp_Okay;
    assign s_axil_bvalid = bvalid;
    assign s_axil_arready = arready;
    assign s_axil_rdata = rdata;
    assign s_axil_rresp = Resp_Okay;
    assign s_axil_rvalid = rvalid;
endmodule
