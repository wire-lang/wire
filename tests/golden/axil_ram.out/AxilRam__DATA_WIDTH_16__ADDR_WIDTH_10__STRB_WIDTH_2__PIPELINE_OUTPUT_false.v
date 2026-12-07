`timescale 1ns / 1ns
module AxilRam__DATA_WIDTH_16__ADDR_WIDTH_10__STRB_WIDTH_2__PIPELINE_OUTPUT_false (
    input wire clk,
    input wire rst,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [9:0] s_axil_awaddr,
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [2:0] s_axil_awprot,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire s_axil_awvalid,
    input wire [15:0] s_axil_wdata,
    input wire [1:0] s_axil_wstrb,
    input wire s_axil_wvalid,
    input wire s_axil_bready,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire [9:0] s_axil_araddr,
    /* verilator lint_on UNUSEDSIGNAL */
    /* verilator lint_off UNUSEDSIGNAL */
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
    reg write_ready;
    initial write_ready = 1'b0;
    reg bvalid;
    initial bvalid = 1'b0;
    reg arready;
    initial arready = 1'b0;
    reg rvalid;
    initial rvalid = 1'b0;
    wire [7:0] lane_1_read_data;
    wire [7:0] lane_0_read_data;
    wire [15:0] lanes = {lane_1_read_data, lane_0_read_data};
    wire [15:0] rdata = lanes;
    wire taken = s_axil_rready;
    wire write = s_axil_awvalid & s_axil_wvalid & (~bvalid | s_axil_bready) & ~write_ready;
    wire lane_0_t0 = write & s_axil_wstrb[0];
    wire [8:0] lane_0_t1 = s_axil_awaddr[9:1];
    wire [7:0] lane_0_t2 = s_axil_wdata[7:0];
    wire read = s_axil_arvalid & (~rvalid | taken) & ~arready;
    wire [8:0] lane_0_t3 = s_axil_araddr[9:1];
    wire lane_1_t0 = write & s_axil_wstrb[1];
    wire [7:0] lane_1_t1 = s_axil_wdata[15:8];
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
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_0 (.clk(clk), .rst(rst), .write(lane_0_t0), .write_addr(lane_0_t1), .write_data(lane_0_t2), .read(read), .read_addr(lane_0_t3), .read_data(lane_0_read_data));
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_1 (.clk(clk), .rst(rst), .write(lane_1_t0), .write_addr(lane_0_t1), .write_data(lane_1_t1), .read(read), .read_addr(lane_0_t3), .read_data(lane_1_read_data));
    assign s_axil_awready = write_ready;
    assign s_axil_wready = write_ready;
    assign s_axil_bresp = Resp_Okay;
    assign s_axil_bvalid = bvalid;
    assign s_axil_arready = arready;
    assign s_axil_rdata = rdata;
    assign s_axil_rresp = Resp_Okay;
    assign s_axil_rvalid = rvalid;
endmodule
