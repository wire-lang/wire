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
    wire _t11 = write_ready;
    wire _t12 = write_ready;
    wire [1:0] _t66 = 2'd0;
    wire [1:0] _t13 = _t66;
    wire _t14 = bvalid;
    wire _t15 = arready;
    wire [7:0] _t39;
    wire [7:0] _t26 = _t39;
    wire [7:0] _t33;
    wire [7:0] _t25 = _t33;
    wire [15:0] _t27 = {_t26, _t25};
    wire [15:0] lanes = _t27;
    wire [15:0] rdata = lanes;
    wire [15:0] _t16 = rdata;
    wire [1:0] _t70 = 2'd0;
    wire [1:0] _t17 = _t70;
    wire _t18 = rvalid;
    wire taken = s_axil_rready;
    wire _t40 = s_axil_awvalid & s_axil_wvalid;
    wire _t41 = ~bvalid;
    wire _t42 = _t41 | s_axil_bready;
    wire _t43 = _t40 & _t42;
    wire _t44 = ~write_ready;
    wire _t45 = _t43 & _t44;
    wire write = _t45;
    wire _t47 = s_axil_wstrb[0];
    wire _t48 = write & _t47;
    wire _t28 = _t48;
    wire [8:0] _t49 = s_axil_awaddr[9:1];
    wire [8:0] _t29 = _t49;
    wire [7:0] _t50 = s_axil_wdata[7:0];
    wire [7:0] _t30 = _t50;
    wire _t51 = ~_t18;
    wire _t52 = _t51 | taken;
    wire _t53 = s_axil_arvalid & _t52;
    wire _t54 = ~arready;
    wire _t55 = _t53 & _t54;
    wire read = _t55;
    wire _t31 = read;
    wire [8:0] _t57 = s_axil_araddr[9:1];
    wire [8:0] _t32 = _t57;
    wire _t58 = s_axil_wstrb[1];
    wire _t59 = write & _t58;
    wire _t34 = _t59;
    wire [8:0] _t60 = s_axil_awaddr[9:1];
    wire [8:0] _t35 = _t60;
    wire [7:0] _t61 = s_axil_wdata[15:8];
    wire [7:0] _t36 = _t61;
    wire _t37 = read;
    wire [8:0] _t62 = s_axil_araddr[9:1];
    wire [8:0] _t38 = _t62;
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
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_0 (.clk(clk), .rst(rst), .write(_t28), .write_addr(_t29), .write_data(_t30), .read(_t31), .read_addr(_t32), .read_data(_t33));
    LaneRam__WIDTH_8__ADDR_WIDTH_9 lane_1 (.clk(clk), .rst(rst), .write(_t34), .write_addr(_t35), .write_data(_t36), .read(_t37), .read_addr(_t38), .read_data(_t39));
    assign s_axil_awready = _t11;
    assign s_axil_wready = _t12;
    assign s_axil_bresp = _t13;
    assign s_axil_bvalid = _t14;
    assign s_axil_arready = _t15;
    assign s_axil_rdata = _t16;
    assign s_axil_rresp = _t17;
    assign s_axil_rvalid = _t18;
endmodule
