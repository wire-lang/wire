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
    reg write_ready;
    initial write_ready = 1'd0;
    reg bvalid;
    initial bvalid = 1'd0;
    reg arready;
    initial arready = 1'd0;
    reg rvalid;
    initial rvalid = 1'd0;
    wire [7:0] _t39;
    wire [7:0] _t33;
    wire [15:0] lanes = {_t39, _t33};
    wire [15:0] rdata = lanes;
    wire taken = s_axil_rready;
    wire _t40 = s_axil_awvalid & s_axil_wvalid;
    wire _t41 = ~bvalid;
    wire _t42 = _t41 | s_axil_bready;
    wire _t43 = _t40 & _t42;
    wire _t44 = ~write_ready;
    wire write = _t43 & _t44;
    wire _t47 = s_axil_wstrb[0];
    wire _t48 = write & _t47;
    wire [8:0] _t49 = s_axil_awaddr[9:1];
    wire [7:0] _t50 = s_axil_wdata[7:0];
    wire _t51 = ~rvalid;
    wire _t52 = _t51 | taken;
    wire _t53 = s_axil_arvalid & _t52;
    wire _t54 = ~arready;
    wire read = _t53 & _t54;
    wire [8:0] _t57 = s_axil_araddr[9:1];
    wire _t58 = s_axil_wstrb[1];
    wire _t59 = write & _t58;
    wire [8:0] _t60 = s_axil_awaddr[9:1];
    wire [7:0] _t61 = s_axil_wdata[15:8];
    wire [8:0] _t62 = s_axil_araddr[9:1];
    wire _t63 = ~s_axil_bready;
    wire _t64 = bvalid & _t63;
    wire _t65 = write | _t64;
    wire _t67 = ~taken;
    wire _t68 = rvalid & _t67;
    wire _t69 = read | _t68;
    always @(posedge clk) begin
        if (rst) begin
            write_ready <= 1'd0;
            bvalid <= 1'd0;
            arready <= 1'd0;
            rvalid <= 1'd0;
        end else begin
            write_ready <= write;
            bvalid <= _t65;
            arready <= read;
            rvalid <= _t69;
        end
    end
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_0 (.clk(clk), .rst(rst), .write(_t48), .write_addr(_t49), .write_data(_t50), .read(read), .read_addr(_t57), .read_data(_t33));
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_1 (.clk(clk), .rst(rst), .write(_t59), .write_addr(_t60), .write_data(_t61), .read(read), .read_addr(_t62), .read_data(_t39));
    assign s_axil_awready = write_ready;
    assign s_axil_wready = write_ready;
    assign s_axil_bresp = 2'd0;
    assign s_axil_bvalid = bvalid;
    assign s_axil_arready = arready;
    assign s_axil_rdata = rdata;
    assign s_axil_rresp = 2'd0;
    assign s_axil_rvalid = rvalid;
endmodule
